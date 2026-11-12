//! Error types for the inbound MX.

#[derive(Debug, thiserror::Error)]
pub enum InboundError {
    #[error("invalid configuration: {0}")]
    Config(String),
    #[error("tls setup failed: {0}")]
    Tls(String),
    #[error("dns resolver setup failed: {0}")]
    Resolver(String),
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
    #[error("migration error: {0}")]
    Migrate(#[from] sqlx::migrate::MigrateError),
    #[error("storage error: {0}")]
    Storage(String),
}

/// Why a report body could not be understood.
#[derive(Debug, thiserror::Error)]
pub enum ReportError {
    #[error("message could not be parsed")]
    Unparseable,
    #[error("no {0} part found")]
    MissingPart(&'static str),
    #[error("decompression failed: {0}")]
    Decompress(String),
    #[error("xml error: {0}")]
    Xml(String),
    #[error("json error: {0}")]
    Json(String),
    #[error("{0}")]
    Invalid(String),
}
