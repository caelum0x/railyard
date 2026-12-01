//! Response helpers: the one error envelope and JSON success bodies.

use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};
use switchyard_core::ApiError;

pub struct AppError(pub ApiError);

impl From<ApiError> for AppError {
    fn from(e: ApiError) -> Self {
        AppError(e)
    }
}

impl From<switchyard_store::StoreError> for AppError {
    fn from(e: switchyard_store::StoreError) -> Self {
        AppError(match e {
            switchyard_store::StoreError::NotFound(w) => ApiError::not_found(format!("{w} not found")),
            switchyard_store::StoreError::Conflict(w) => ApiError::new(409, "conflict", w),
            switchyard_store::StoreError::Db(w) => {
                tracing::error!(error = %w, "store error");
                ApiError::internal("storage error")
            }
        })
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let status = StatusCode::from_u16(self.0.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let mut resp = (status, Json(self.0.body())).into_response();
        if self.0.status == 401 {
            resp.headers_mut().insert("www-authenticate", HeaderValue::from_static("Bearer realm=\"switchyard\""));
        }
        resp
    }
}

pub type ApiResult = Result<Response, AppError>;

pub fn ok(data: Value) -> Response {
    Json(json!({ "ok": true, "data": data })).into_response()
}

pub fn with_headers(mut resp: Response, headers: &[(&'static str, String)]) -> Response {
    let h: &mut HeaderMap = resp.headers_mut();
    for (k, v) in headers {
        if let Ok(v) = HeaderValue::from_str(v) {
            h.insert(*k, v);
        }
    }
    resp
}

/// The caller's address as Caddy forwards it: the first address in
/// `X-Forwarded-For`/`CF-Connecting-IP`, or `"unknown"` behind neither.
/// Shared by OAuth client registration rate limiting (`routes::oauth`) and
/// copied-key source detection (`principal::authenticate`) so both agree on
/// what "the client's IP" means.
pub fn client_ip(headers: &HeaderMap) -> String {
    ["x-forwarded-for", "cf-connecting-ip"]
        .iter()
        .filter_map(|n| headers.get(*n).and_then(|v| v.to_str().ok()))
        .filter_map(|v| v.split(',').next().map(str::trim).filter(|s| !s.is_empty()))
        .next()
        .unwrap_or("unknown")
        .to_string()
}

pub fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

/// `Access-Control-Allow-Origin: *` on a response. Used only for the public,
/// bearer-token-gated (never cookie-gated) agentic-web artifacts and `/mcp`:
/// the open-agentic-web profile requires these be fetchable cross-origin by a
/// peer agent site's browser runtime (spec s3.3/3.4 -- "CORS-enabled hosting
/// allows browsers on other origins to fetch these public artifacts").
pub fn with_cors(resp: Response) -> Response {
    with_headers(resp, &[("access-control-allow-origin", "*".to_string())])
}

/// Generic CORS preflight (`OPTIONS`) answer for the same routes `with_cors`
/// covers -- `Authorization` and `Content-Type` are both non-"simple"
/// request headers, so a browser preflights `POST /mcp` before the real call.
pub async fn cors_preflight() -> Response {
    let mut resp = StatusCode::NO_CONTENT.into_response();
    let h = resp.headers_mut();
    h.insert("access-control-allow-origin", HeaderValue::from_static("*"));
    h.insert("access-control-allow-methods", HeaderValue::from_static("GET, POST, OPTIONS"));
    h.insert("access-control-allow-headers", HeaderValue::from_static("authorization, content-type"));
    h.insert("access-control-max-age", HeaderValue::from_static("86400"));
    resp
}
