//! Signed HTTPS client with OCI error decoding and `opc-next-page` paging.

use std::time::Duration;

use chrono::Utc;
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use reqwest::header::{HeaderMap, HeaderValue};
use reqwest::{Method, StatusCode};
use serde::de::DeserializeOwned;
use serde::Serialize;

use crate::config::OciConfig;
use crate::error::OciError;
use crate::signer::Signer;

/// RFC 3986 unreserved characters stay; everything else is percent-encoded.
const QUERY_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

/// Percent-encodes one query value the way OCI expects in the signing string.
pub fn encode_query(value: &str) -> String {
    utf8_percent_encode(value, QUERY_SET).to_string()
}

/// Builds `path?k=v&k2=v2` with encoded values, skipping `None`s.
pub fn with_query(path: &str, params: &[(&str, Option<&str>)]) -> String {
    let mut out = path.to_owned();
    let mut first = true;
    for (k, v) in params {
        let Some(v) = v else { continue };
        out.push(if first { '?' } else { '&' });
        first = false;
        out.push_str(k);
        out.push('=');
        out.push_str(&encode_query(v));
    }
    out
}

#[derive(serde::Deserialize)]
struct ApiErrorBody {
    code: Option<String>,
    message: Option<String>,
}

pub struct OciClient {
    http: reqwest::Client,
    signer: Signer,
    cfg: OciConfig,
}

impl OciClient {
    pub fn new(cfg: OciConfig) -> Result<Self, OciError> {
        let signer = Signer::new(&cfg)?;
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .user_agent("scribase-mail-oci/0.1")
            .build()?;
        Ok(OciClient { http, signer, cfg })
    }

    pub fn from_env() -> Result<Self, OciError> {
        Self::new(OciConfig::from_env()?)
    }

    pub fn config(&self) -> &OciConfig {
        &self.cfg
    }

    async fn send(
        &self,
        method: Method,
        host: &str,
        path_and_query: &str,
        body: Option<Vec<u8>>,
        retry_token: Option<&str>,
    ) -> Result<reqwest::Response, OciError> {
        let signed = self.signer.sign(
            method.as_str(),
            host,
            path_and_query,
            body.as_deref(),
            Utc::now(),
        )?;
        let mut headers = HeaderMap::new();
        let hv = |s: &str| {
            HeaderValue::from_str(s).map_err(|e| OciError::Config(format!("bad header value: {e}")))
        };
        headers.insert("date", hv(&signed.date)?);
        headers.insert("host", hv(host)?);
        headers.insert("authorization", hv(&signed.authorization)?);
        headers.insert("accept", HeaderValue::from_static("application/json"));
        if let Some(sha) = &signed.content_sha256 {
            headers.insert("x-content-sha256", hv(sha)?);
            headers.insert("content-type", HeaderValue::from_static("application/json"));
        }
        if let Some(len) = signed.content_length {
            headers.insert("content-length", hv(&len.to_string())?);
        }
        if let Some(token) = retry_token {
            headers.insert("opc-retry-token", hv(token)?);
        }
        let url = format!("https://{host}{path_and_query}");
        tracing::debug!(%method, %url, "oci request");
        let mut req = self.http.request(method, &url).headers(headers);
        if let Some(b) = body {
            req = req.body(b);
        }
        let resp = req.send().await?;
        let status = resp.status();
        if status.is_success() {
            return Ok(resp);
        }
        let request_id = resp
            .headers()
            .get("opc-request-id")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let text = resp.text().await.unwrap_or_default();
        let parsed: Option<ApiErrorBody> = serde_json::from_str(&text).ok();
        Err(OciError::Api {
            status: status.as_u16(),
            code: parsed
                .as_ref()
                .and_then(|p| p.code.clone())
                .unwrap_or_else(|| status.canonical_reason().unwrap_or("Error").to_owned()),
            message: parsed.and_then(|p| p.message).unwrap_or(text),
            request_id,
        })
    }

    async fn decode<T: DeserializeOwned>(resp: reqwest::Response) -> Result<T, OciError> {
        if resp.status() == StatusCode::NO_CONTENT {
            return serde_json::from_str("null").map_err(|e| OciError::Decode(e.to_string()));
        }
        let text = resp.text().await?;
        serde_json::from_str(&text).map_err(|e| {
            OciError::Decode(format!(
                "{e}; body: {}",
                text.chars().take(300).collect::<String>()
            ))
        })
    }

    pub async fn get_json<T: DeserializeOwned>(
        &self,
        host: &str,
        path_and_query: &str,
    ) -> Result<T, OciError> {
        let resp = self
            .send(Method::GET, host, path_and_query, None, None)
            .await?;
        Self::decode(resp).await
    }

    /// Accepts both list shapes OCI uses: a bare JSON array (senders,
    /// suppressions, limits) or a collection object `{"items": [...]}`
    /// (email domains, DKIMs, return paths).
    async fn decode_list<T: DeserializeOwned>(resp: reqwest::Response) -> Result<Vec<T>, OciError> {
        let value: serde_json::Value = Self::decode(resp).await?;
        let items = match value {
            serde_json::Value::Array(a) => serde_json::Value::Array(a),
            serde_json::Value::Object(mut o) => o
                .remove("items")
                .ok_or_else(|| OciError::Decode("list response object has no `items`".into()))?,
            serde_json::Value::Null => serde_json::Value::Array(Vec::new()),
            other => return Err(OciError::Decode(format!("unexpected list shape: {other}"))),
        };
        serde_json::from_value(items).map_err(|e| OciError::Decode(e.to_string()))
    }

    /// Follows `opc-next-page` until the list is exhausted.
    pub async fn get_all<T: DeserializeOwned>(
        &self,
        host: &str,
        path_and_query: &str,
    ) -> Result<Vec<T>, OciError> {
        let mut items = Vec::new();
        let mut page: Option<String> = None;
        for _ in 0..200 {
            let pq = match &page {
                Some(p) => format!(
                    "{path_and_query}{}page={}",
                    if path_and_query.contains('?') {
                        "&"
                    } else {
                        "?"
                    },
                    encode_query(p)
                ),
                None => path_and_query.to_owned(),
            };
            let resp = self.send(Method::GET, host, &pq, None, None).await?;
            let next = resp
                .headers()
                .get("opc-next-page")
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned);
            let batch: Vec<T> = Self::decode_list(resp).await?;
            items.extend(batch);
            match next {
                Some(n) if !n.is_empty() => page = Some(n),
                _ => return Ok(items),
            }
        }
        Err(OciError::Decode(
            "pagination did not terminate after 200 pages".into(),
        ))
    }

    /// POST with a JSON body. `retry_token` makes creates idempotent on OCI's side.
    pub async fn post_json<B: Serialize, T: DeserializeOwned>(
        &self,
        host: &str,
        path: &str,
        body: &B,
        retry_token: Option<&str>,
    ) -> Result<T, OciError> {
        let bytes = serde_json::to_vec(body).map_err(|e| OciError::Decode(e.to_string()))?;
        let resp = self
            .send(Method::POST, host, path, Some(bytes), retry_token)
            .await?;
        Self::decode(resp).await
    }

    pub async fn delete(&self, host: &str, path: &str) -> Result<(), OciError> {
        self.send(Method::DELETE, host, path, None, None).await?;
        Ok(())
    }

    pub fn email_host(&self) -> String {
        self.cfg.email_host()
    }
}
