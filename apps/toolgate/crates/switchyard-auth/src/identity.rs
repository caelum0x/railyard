//! Who the human at the consent screen is. Sign-in reuses Scribase auth: the
//! consent and device pages accept a Scribase session and resolve it through
//! Scribase's `/v1/account`, so Switchyard builds no login of its own.

use std::collections::HashMap;
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use switchyard_core::ApiError;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct User {
    pub id: String,
    pub email: String,
}

#[async_trait]
pub trait IdentityProvider: Send + Sync {
    async fn user_from_session(&self, session_token: &str) -> Result<User, ApiError>;
    /// Where to send a browser without a session (`return_to` comes back after sign-in).
    fn login_url(&self, return_to: &str) -> Option<String>;

    /// Whether [`request_email_code`] / [`verify_email_code`] are real on this
    /// deployment (so the sign-in page knows whether to render that form at
    /// all, instead of letting a dev-mode `StaticIdentity` 501 on submit).
    fn supports_email_signin(&self) -> bool {
        false
    }

    /// Inline email-code sign-in, step 1: ask the identity provider to send a
    /// one-time code to `email`. Implementations should be enumeration-safe
    /// (answer the same way for an unknown address). The default answers
    /// `501` so a deployment with no email sign-in path (dev's
    /// `StaticIdentity`) gets a clear error instead of a silent no-op.
    async fn request_email_code(&self, _email: &str) -> Result<(), ApiError> {
        Err(ApiError::new(501, "not_implemented", "email sign-in is not available on this deployment"))
    }

    /// Inline email-code sign-in, step 2: redeem `code` for a session token
    /// that [`user_from_session`] accepts. Default: see [`request_email_code`].
    async fn verify_email_code(&self, _email: &str, _code: &str) -> Result<String, ApiError> {
        Err(ApiError::new(501, "not_implemented", "email sign-in is not available on this deployment"))
    }
}

pub struct ScribaseIdentity {
    http: reqwest::Client,
    api_base: String,
    console_login: Option<String>,
}

impl ScribaseIdentity {
    pub fn new(api_base: &str, console_login: Option<&str>) -> Self {
        let http = reqwest::Client::builder().timeout(Duration::from_secs(10)).build().expect("reqwest");
        ScribaseIdentity { http, api_base: api_base.trim_end_matches('/').into(), console_login: console_login.map(str::to_string) }
    }
}

#[async_trait]
impl IdentityProvider for ScribaseIdentity {
    async fn user_from_session(&self, session_token: &str) -> Result<User, ApiError> {
        let resp = self
            .http
            .get(format!("{}/v1/account", self.api_base))
            .bearer_auth(session_token)
            .send()
            .await
            .map_err(|e| ApiError::new(503, "identity_unavailable", e.to_string()))?;
        if !resp.status().is_success() {
            return Err(ApiError::unauthorized("Scribase session is not valid; sign in again"));
        }
        let v: Value = resp.json().await.map_err(|e| ApiError::new(502, "identity_bad_response", e.to_string()))?;
        let v = v.get("data").cloned().unwrap_or(v);
        let id = ["id", "user_id", "subject", "sub"].iter().find_map(|k| v.get(*k).and_then(Value::as_str)).unwrap_or_default();
        let email = v.get("email").and_then(Value::as_str).unwrap_or_default();
        if id.is_empty() {
            return Err(ApiError::new(502, "identity_bad_response", "Scribase account has no id"));
        }
        Ok(User { id: id.into(), email: email.into() })
    }

    fn login_url(&self, return_to: &str) -> Option<String> {
        self.console_login.as_ref().map(|l| {
            let enc: String = url::form_urlencoded::byte_serialize(return_to.as_bytes()).collect();
            format!("{l}?next={enc}")
        })
    }

    fn supports_email_signin(&self) -> bool {
        true
    }

    /// `POST {api_base}/v1/auth/builtin/magic-link/request` -- unauthenticated,
    /// enumeration-safe (the platform answers `{"requested":true}` whether or
    /// not the address has an account), rate-limited server-side. A real
    /// cross-domain-cookie-free sign-in: toolgate.scribase.com never needs a
    /// session on console.scribase.com or api.scribase.com, it just relays the
    /// human's email/code and keeps its own `scribase_session` cookie.
    async fn request_email_code(&self, email: &str) -> Result<(), ApiError> {
        let resp = self
            .http
            .post(format!("{}/v1/auth/builtin/magic-link/request", self.api_base))
            .json(&serde_json::json!({ "email": email }))
            .send()
            .await
            .map_err(|e| ApiError::new(503, "identity_unavailable", e.to_string()))?;
        if !resp.status().is_success() {
            return Err(ApiError::new(502, "identity_bad_response", "could not send the sign-in code; try again shortly"));
        }
        Ok(())
    }

    /// `POST {api_base}/v1/auth/builtin/magic-link/verify` with `{email, code}`
    /// (the 6-digit code, not the emailed link token). On success the
    /// platform returns `session.token`, a `scb_sess_...` bearer session
    /// that [`user_from_session`]'s own `/v1/account` call already accepts --
    /// the exact token shape password/signup login issue, so no new
    /// validation path is needed on the Toolgate side. An MFA-enabled
    /// account gets an `mfa_challenge` response instead of a session; that is
    /// surfaced as a clear, non-silent error rather than treated as success.
    async fn verify_email_code(&self, email: &str, code: &str) -> Result<String, ApiError> {
        let resp = self
            .http
            .post(format!("{}/v1/auth/builtin/magic-link/verify", self.api_base))
            .json(&serde_json::json!({ "email": email, "code": code }))
            .send()
            .await
            .map_err(|e| ApiError::new(503, "identity_unavailable", e.to_string()))?;
        if !resp.status().is_success() {
            return Err(ApiError::unauthorized("that code was not accepted; request a new one"));
        }
        let v: Value = resp.json().await.map_err(|e| ApiError::new(502, "identity_bad_response", e.to_string()))?;
        if let Some(token) = v.pointer("/session/token").and_then(Value::as_str) {
            return Ok(token.to_string());
        }
        let status = v.get("status").and_then(Value::as_str).unwrap_or("unknown");
        Err(ApiError::new(
            409,
            "signin_unsupported",
            format!("sign-in did not return a session (status: {status}); this account may need MFA, which this sign-in page does not support yet"),
        ))
    }
}

/// Fixed session tokens (tests; `SWITCHYARD_DEV_SESSIONS=token:user:email,...` for local dev).
#[derive(Default)]
pub struct StaticIdentity {
    sessions: HashMap<String, User>,
}

impl StaticIdentity {
    pub fn new(entries: &[(&str, &str, &str)]) -> Self {
        StaticIdentity { sessions: entries.iter().map(|(t, id, email)| (t.to_string(), User { id: id.to_string(), email: email.to_string() })).collect() }
    }
    pub fn parse(spec: &str) -> Self {
        let mut s = StaticIdentity::default();
        for e in spec.split(',').filter(|e| !e.trim().is_empty()) {
            let parts: Vec<&str> = e.trim().splitn(3, ':').collect();
            if parts.len() == 3 {
                s.sessions.insert(parts[0].into(), User { id: parts[1].into(), email: parts[2].into() });
            }
        }
        s
    }
}

#[async_trait]
impl IdentityProvider for StaticIdentity {
    async fn user_from_session(&self, session_token: &str) -> Result<User, ApiError> {
        self.sessions.get(session_token).cloned().ok_or_else(|| ApiError::unauthorized("unknown session"))
    }
    fn login_url(&self, _return_to: &str) -> Option<String> {
        None
    }
}
