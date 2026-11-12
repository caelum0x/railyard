//! Crate error type. Jobs never panic: every failure is a value that ends up in
//! `dlv_check_runs.error` and a log line.

#[derive(Debug, thiserror::Error)]
pub enum DlvError {
    #[error("database: {0}")]
    Db(#[from] sqlx::Error),
    #[error("dns: {0}")]
    Dns(String),
    #[error("http: {0}")]
    Http(#[from] reqwest::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("config: {0}")]
    Config(String),
    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, DlvError>;

impl DlvError {
    pub fn other(msg: impl Into<String>) -> Self {
        Self::Other(msg.into())
    }
}
