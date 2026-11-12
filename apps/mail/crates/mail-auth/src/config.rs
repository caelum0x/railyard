use std::time::Duration;

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("{name} must be a positive integer, got {value:?}")]
    BadInteger { name: &'static str, value: String },
    #[error("{name} must be true or false, got {value:?}")]
    BadBool { name: &'static str, value: String },
    #[error("{name} must be an http(s) URL without a trailing path, got {value:?}")]
    BadUrl { name: &'static str, value: String },
}

/// Runtime settings. Read with [`AuthConfig::from_env`] or build by hand.
#[derive(Debug, Clone)]
pub struct AuthConfig {
    /// Bearer token for `/auth/admin/*`. `None` disables the admin API (503).
    pub admin_token: Option<String>,
    /// Base URL the links in emails point at, e.g. `https://mail.scribase.com`.
    pub public_base_url: String,
    pub issuer: String,
    pub magic_link_ttl: Duration,
    pub otp_ttl: Duration,
    pub jwt_ttl: Duration,
    pub otp_max_attempts: i32,
    pub email_rate_limit_per_hour: i64,
    pub ip_rate_limit_per_hour: i64,
    /// Read the client IP from `X-Forwarded-For` (only behind a trusted proxy).
    pub trust_proxy: bool,
}

impl Default for AuthConfig {
    fn default() -> Self {
        Self {
            admin_token: None,
            public_base_url: "http://127.0.0.1:8791".to_string(),
            issuer: "scribase-mail-auth".to_string(),
            magic_link_ttl: Duration::from_secs(15 * 60),
            otp_ttl: Duration::from_secs(10 * 60),
            jwt_ttl: Duration::from_secs(60 * 60),
            otp_max_attempts: 5,
            email_rate_limit_per_hour: 5,
            ip_rate_limit_per_hour: 30,
            trust_proxy: false,
        }
    }
}

impl AuthConfig {
    /// Read every `AUTH_*` variable, falling back to [`Default`].
    pub fn from_env() -> Result<Self, ConfigError> {
        let d = Self::default();
        let public_base_url = env_string("AUTH_PUBLIC_BASE_URL").unwrap_or(d.public_base_url);
        validate_base_url("AUTH_PUBLIC_BASE_URL", &public_base_url)?;
        Ok(Self {
            admin_token: env_string("AUTH_ADMIN_TOKEN"),
            public_base_url,
            issuer: env_string("AUTH_ISSUER").unwrap_or(d.issuer),
            magic_link_ttl: env_secs("AUTH_MAGIC_LINK_TTL_SECS", d.magic_link_ttl)?,
            otp_ttl: env_secs("AUTH_OTP_TTL_SECS", d.otp_ttl)?,
            jwt_ttl: env_secs("AUTH_JWT_TTL_SECS", d.jwt_ttl)?,
            otp_max_attempts: env_int("AUTH_OTP_MAX_ATTEMPTS", i64::from(d.otp_max_attempts))?
                .clamp(1, 1000) as i32,
            email_rate_limit_per_hour: env_int(
                "AUTH_EMAIL_RATE_LIMIT",
                d.email_rate_limit_per_hour,
            )?,
            ip_rate_limit_per_hour: env_int("AUTH_IP_RATE_LIMIT", d.ip_rate_limit_per_hour)?,
            trust_proxy: env_bool("AUTH_TRUST_PROXY", d.trust_proxy)?,
        })
    }

    /// `true` when `AUTH_ENV=production`; used to refuse generated signing keys.
    pub fn is_production() -> bool {
        std::env::var("AUTH_ENV")
            .map(|v| v.eq_ignore_ascii_case("production"))
            .unwrap_or(false)
    }
}

fn env_string(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn env_int(name: &'static str, default: i64) -> Result<i64, ConfigError> {
    match env_string(name) {
        None => Ok(default),
        Some(raw) => raw
            .parse::<i64>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or(ConfigError::BadInteger { name, value: raw }),
    }
}

fn env_secs(name: &'static str, default: Duration) -> Result<Duration, ConfigError> {
    let secs = env_int(name, default.as_secs() as i64)?;
    Ok(Duration::from_secs(secs as u64))
}

fn env_bool(name: &'static str, default: bool) -> Result<bool, ConfigError> {
    match env_string(name) {
        None => Ok(default),
        Some(raw) => match raw.to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" => Ok(true),
            "0" | "false" | "no" => Ok(false),
            _ => Err(ConfigError::BadBool { name, value: raw }),
        },
    }
}

fn validate_base_url(name: &'static str, value: &str) -> Result<(), ConfigError> {
    let parsed = url::Url::parse(value).map_err(|_| ConfigError::BadUrl {
        name,
        value: value.to_string(),
    })?;
    let ok = matches!(parsed.scheme(), "http" | "https")
        && parsed.host_str().is_some()
        && parsed.query().is_none()
        && parsed.fragment().is_none();
    if ok {
        Ok(())
    } else {
        Err(ConfigError::BadUrl {
            name,
            value: value.to_string(),
        })
    }
}
