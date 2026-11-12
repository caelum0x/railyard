//! Error types for the submission server.

use thiserror::Error;

/// Start-up / configuration failures.
#[derive(Debug, Error)]
pub enum SubmitError {
    #[error("configuration: {0}")]
    Config(String),
    #[error("tls: {0}")]
    Tls(String),
    #[error("bind {0}: {1}")]
    Bind(String, std::io::Error),
}

/// An SMTP reply we send back for a rejected step. `code` is the 3-digit
/// reply code, `enhanced` the RFC 3463 status, `text` the human line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub code: u16,
    pub enhanced: &'static str,
    pub text: String,
}

impl Reply {
    pub fn new(code: u16, enhanced: &'static str, text: impl Into<String>) -> Self {
        Self {
            code,
            enhanced,
            text: text.into(),
        }
    }

    /// Wire form, CRLF-terminated.
    pub fn line(&self) -> String {
        format!("{} {} {}\r\n", self.code, self.enhanced, self.text)
    }

    /// 4xx/5xx replies that should end the connection.
    pub fn closes_connection(&self) -> bool {
        self.code == 421 || self.code == 554
    }

    pub fn ok(text: impl Into<String>) -> Self {
        Self::new(250, "2.0.0", text)
    }

    pub fn bad_sequence(text: &str) -> Self {
        Self::new(503, "5.5.1", text)
    }

    pub fn syntax(text: &str) -> Self {
        Self::new(501, "5.5.4", text)
    }

    pub fn auth_required() -> Self {
        Self::new(530, "5.7.0", "Authentication required")
    }

    pub fn tls_required() -> Self {
        Self::new(530, "5.7.0", "Must issue a STARTTLS command first")
    }

    pub fn auth_failed() -> Self {
        Self::new(535, "5.7.8", "Authentication credentials invalid")
    }

    pub fn too_many_auth_failures() -> Self {
        Self::new(
            421,
            "4.7.0",
            "Too many failed authentication attempts, try again later",
        )
    }

    pub fn temp_failure(text: &str) -> Self {
        Self::new(451, "4.3.0", text)
    }

    pub fn too_big() -> Self {
        Self::new(
            552,
            "5.3.4",
            "Message size exceeds fixed maximum message size",
        )
    }

    pub fn sender_rejected(text: &str) -> Self {
        Self::new(550, "5.7.1", text)
    }

    pub fn message_rejected(text: &str) -> Self {
        Self::new(550, "5.6.0", text)
    }
}
