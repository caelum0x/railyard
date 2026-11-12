//! Error type for the OCI control plane client.

#[derive(Debug, thiserror::Error)]
pub enum OciError {
    #[error("invalid OCI configuration: {0}")]
    Config(String),
    #[error("OCI API key problem: {0}")]
    Key(String),
    #[error("http transport error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("could not decode OCI response: {0}")]
    Decode(String),
    /// The API answered with a non-2xx status and (usually) a JSON error body.
    #[error("OCI {status} {code}: {message}{}", request_id.as_deref().map(|r| format!(" (opc-request-id {r})")).unwrap_or_default())]
    Api {
        status: u16,
        code: String,
        message: String,
        request_id: Option<String>,
    },
}

impl OciError {
    pub fn status(&self) -> Option<u16> {
        match self {
            OciError::Api { status, .. } => Some(*status),
            _ => None,
        }
    }

    pub fn is_not_found(&self) -> bool {
        self.status() == Some(404)
    }

    pub fn is_conflict(&self) -> bool {
        self.status() == Some(409)
    }

    pub fn is_not_authenticated(&self) -> bool {
        self.status() == Some(401)
    }
}
