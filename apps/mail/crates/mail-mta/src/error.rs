//! Error types for the outbound MTA.

use crate::reply::Reply;

/// Errors raised while talking SMTP to one remote host.
#[derive(Debug, thiserror::Error)]
pub enum SmtpError {
    #[error("i/o error during {phase}: {source}")]
    Io {
        phase: &'static str,
        #[source]
        source: std::io::Error,
    },
    #[error("timeout during {0}")]
    Timeout(&'static str),
    #[error("protocol error: {0}")]
    Protocol(String),
    #[error("tls error: {0}")]
    Tls(String),
    #[error("unexpected reply during {phase}: {reply}")]
    Reply { phase: &'static str, reply: Reply },
    #[error("message too large for server ({size} > {limit})")]
    TooLarge { size: usize, limit: usize },
    #[error("server does not offer STARTTLS but TLS is required")]
    TlsRequired,
    #[error("server does not support SMTPUTF8 but an address needs it")]
    Utf8Unsupported,
}

impl SmtpError {
    pub fn io(phase: &'static str, source: std::io::Error) -> Self {
        SmtpError::Io { phase, source }
    }

    /// True when the failure is about this connection, not the message,
    /// so trying the next MX host makes sense.
    pub fn is_connection_level(&self) -> bool {
        match self {
            SmtpError::Io { .. } | SmtpError::Timeout(_) | SmtpError::Tls(_) => true,
            SmtpError::Protocol(_) | SmtpError::TlsRequired => true,
            SmtpError::Reply { phase, reply } => {
                matches!(*phase, "greeting" | "ehlo" | "starttls" | "auth") || reply.code == 421
            }
            SmtpError::TooLarge { .. } | SmtpError::Utf8Unsupported => false,
        }
    }

    /// The reply this error carries, if the server actually answered.
    pub fn reply(&self) -> Option<&Reply> {
        match self {
            SmtpError::Reply { reply, .. } => Some(reply),
            _ => None,
        }
    }
}

/// Errors from DNS resolution of a destination domain.
#[derive(Debug, Clone, thiserror::Error)]
pub enum DnsError {
    /// RFC 7505 null MX: the domain explicitly refuses mail.
    #[error("domain publishes a null MX and does not accept mail")]
    NullMx,
    #[error("domain does not exist")]
    NoSuchDomain,
    #[error("no address records for any mail exchanger")]
    NoAddresses,
    #[error("temporary dns failure: {0}")]
    Temporary(String),
    #[error("permanent dns failure: {0}")]
    Permanent(String),
}

impl DnsError {
    pub fn is_permanent(&self) -> bool {
        matches!(
            self,
            DnsError::NullMx | DnsError::NoSuchDomain | DnsError::Permanent(_)
        )
    }
}

/// Configuration and start-up errors.
#[derive(Debug, thiserror::Error)]
pub enum MtaError {
    #[error("invalid configuration: {0}")]
    Config(String),
    #[error("dns resolver setup failed: {0}")]
    Resolver(String),
    #[error("tls setup failed: {0}")]
    Tls(String),
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
    #[error("migration error: {0}")]
    Migrate(#[from] sqlx::migrate::MigrateError),
}
