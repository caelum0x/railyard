//! Configuration from the environment. Secrets are read once at startup and
//! never logged.

use std::collections::BTreeMap;

#[derive(Clone, Debug)]
pub struct Settings {
    /// Public base URL (OAuth issuer, MCP resource, llms.txt links).
    pub public_url: String,
    /// Mint account captured calls settle to (Switchyard revenue).
    pub mint_revenue_account: Option<String>,
    /// Checkout provider for top-ups (`dodo` by default).
    pub topup_provider: String,
    pub topup_success_url: Option<String>,
    /// Operator token for `/admin`.
    pub admin_token: Option<String>,
    /// Secret mixed into consent-form CSRF tokens.
    pub form_secret: String,
    /// Non-secret adapter config (`relay_url`, `rally_url`, `searxng_url`, ...).
    pub adapter_config: BTreeMap<String, String>,
    /// Platform service credentials for our own products, by provider id.
    pub platform_credentials: BTreeMap<String, String>,
    pub cache_bytes: usize,
    pub idempotency_hours: i64,
    /// OAuth app credentials by provider id, for connecting a team's own
    /// account (`SWITCHYARD_OAUTH_CLIENTS` = `{"github": {"client_id": "...", "client_secret": "..."}}`).
    pub oauth_clients: BTreeMap<String, OAuthClient>,
    /// Public self-serve signup (`POST /v1/auth/signup`, backlog item 6): on
    /// by default (it's the primary onboarding path, not an opt-in extra,
    /// same rule as Vend's signup flag) -- set `SWITCHYARD_SIGNUP_DISABLED=1`
    /// to go back to admin-token-curl-only onboarding.
    pub signup_enabled: bool,
}

/// One OAuth app registration.
#[derive(Clone, serde::Deserialize)]
pub struct OAuthClient {
    pub client_id: String,
    pub client_secret: String,
}

impl std::fmt::Debug for OAuthClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OAuthClient")
            .field("client_id", &self.client_id)
            .finish_non_exhaustive()
    }
}

/// Parse `SWITCHYARD_OAUTH_CLIENTS`; a malformed value is an error, not silence.
pub fn parse_oauth_clients(raw: Option<&str>) -> Result<BTreeMap<String, OAuthClient>, String> {
    match raw {
        None => Ok(BTreeMap::new()),
        Some(v) => serde_json::from_str(v)
            .map_err(|e| format!("SWITCHYARD_OAUTH_CLIENTS is not valid JSON: {e}")),
    }
}

impl Settings {
    pub fn for_tests(public_url: &str) -> Self {
        Settings {
            public_url: public_url.trim_end_matches('/').into(),
            mint_revenue_account: Some("acct_switchyard_revenue".into()),
            topup_provider: "dodo".into(),
            topup_success_url: None,
            admin_token: Some("admin-test-token".into()),
            form_secret: "test-form-secret".into(),
            adapter_config: BTreeMap::new(),
            platform_credentials: BTreeMap::new(),
            cache_bytes: 32 * 1024 * 1024,
            idempotency_hours: 24,
            oauth_clients: BTreeMap::new(),
            signup_enabled: true,
        }
    }
}

fn env(k: &str) -> Option<String> {
    std::env::var(k).ok().filter(|v| !v.trim().is_empty())
}

/// Adapter config keys and the env vars they come from.
pub const ADAPTER_ENV: &[(&str, &str)] = &[
    ("relay_url", "SWITCHYARD_RELAY_URL"),
    ("scribase_url", "SWITCHYARD_SCRIBASE_URL"),
    (
        "scribase_project_domain",
        "SWITCHYARD_SCRIBASE_PROJECT_DOMAIN",
    ),
    ("rally_url", "SWITCHYARD_RALLY_URL"),
    ("menivor_url", "SWITCHYARD_MENIVOR_URL"),
    ("searxng_url", "SWITCHYARD_SEARXNG_URL"),
    ("contact_email", "SWITCHYARD_CONTACT_EMAIL"),
];

/// Platform credentials for own products (used when a team has none stored).
pub const PLATFORM_ENV: &[(&str, &str)] = &[
    ("rally", "SWITCHYARD_RALLY_TOKEN"),
    ("menivor", "SWITCHYARD_MENIVOR_TOKEN"),
];

/// Real production base URLs for the "own product" catalog tools
/// (`scribase.*`, `rally.*`, `menivor.*`) when the operator has not set an
/// override. Before this, `SWITCHYARD_SCRIBASE_URL`/`_RALLY_URL`/`_MENIVOR_URL`
/// being unset made `config_url` fail every call, so those tools were
/// permanently dead on every deployment that never set them — not "byo_required
/// and off" as the catalog entries imply, just unreachable. Same "on by
/// default, not an opt-in extra" rule [`Settings::from_env`]'s
/// `signup_enabled` already applies. `relay_url`/`searxng_url`/`contact_email`/
/// `scribase_project_domain` are deliberately left with no default: relay is
/// already always set per deployment, and a wrong default host for the
/// magic-link project-domain allowlist would be a real security loosening,
/// not a convenience.
#[must_use]
fn default_adapter_url(key: &str) -> Option<&'static str> {
    match key {
        "scribase_url" => Some("https://api.scribase.com"),
        "rally_url" => Some("https://vcpeer.com"),
        "menivor_url" => Some("https://api.menivor.com"),
        _ => None,
    }
}

/// The `adapter_config` map: each key from `ADAPTER_ENV`'s matching env var,
/// falling back to [`default_adapter_url`] when unset. A pure function of
/// its env lookup so tests never have to mutate real process env vars.
#[must_use]
fn build_adapter_config(env: impl Fn(&str) -> Option<String>) -> BTreeMap<String, String> {
    let mut adapter_config = BTreeMap::new();
    for (k, e) in ADAPTER_ENV {
        if let Some(v) = env(e).or_else(|| default_adapter_url(k).map(str::to_owned)) {
            adapter_config.insert(k.to_string(), v);
        }
    }
    adapter_config
}

impl Settings {
    pub fn from_env() -> Self {
        let public_url =
            env("SWITCHYARD_PUBLIC_URL").unwrap_or_else(|| "http://127.0.0.1:8130".into());
        let adapter_config = build_adapter_config(env);
        let mut platform_credentials = BTreeMap::new();
        for (p, e) in PLATFORM_ENV {
            if let Some(v) = env(e) {
                platform_credentials.insert(p.to_string(), v);
            }
        }
        Settings {
            public_url: public_url.trim_end_matches('/').into(),
            mint_revenue_account: env("SWITCHYARD_MINT_REVENUE_ACCOUNT"),
            topup_provider: env("SWITCHYARD_TOPUP_PROVIDER").unwrap_or_else(|| "dodo".into()),
            topup_success_url: env("SWITCHYARD_TOPUP_SUCCESS_URL"),
            admin_token: env("SWITCHYARD_ADMIN_TOKEN"),
            form_secret: env("SWITCHYARD_FORM_SECRET")
                .unwrap_or_else(switchyard_auth::random_token),
            adapter_config,
            platform_credentials,
            cache_bytes: env("SWITCHYARD_CACHE_MB")
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(32)
                * 1024
                * 1024,
            idempotency_hours: 24,
            oauth_clients: parse_oauth_clients(env("SWITCHYARD_OAUTH_CLIENTS").as_deref())
                .unwrap_or_else(|e| {
                    tracing::error!(error = %e, "OAuth connect disabled");
                    BTreeMap::new()
                }),
            signup_enabled: env("SWITCHYARD_SIGNUP_DISABLED").as_deref() != Some("1"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_env(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn own_product_tools_default_on_with_no_env_set() {
        let config = build_adapter_config(no_env);
        assert_eq!(
            config.get("scribase_url").map(String::as_str),
            Some("https://api.scribase.com")
        );
        assert_eq!(
            config.get("rally_url").map(String::as_str),
            Some("https://vcpeer.com")
        );
        assert_eq!(
            config.get("menivor_url").map(String::as_str),
            Some("https://api.menivor.com")
        );
    }

    #[test]
    fn relay_and_searxng_and_contact_email_and_scribase_project_domain_stay_unset_by_default() {
        let config = build_adapter_config(no_env);
        assert!(!config.contains_key("relay_url"));
        assert!(!config.contains_key("searxng_url"));
        assert!(!config.contains_key("contact_email"));
        assert!(!config.contains_key("scribase_project_domain"));
    }

    #[test]
    fn an_explicit_env_override_wins_over_the_default() {
        let config = build_adapter_config(|k| {
            (k == "SWITCHYARD_SCRIBASE_URL").then(|| "https://scribase.internal.test".to_owned())
        });
        assert_eq!(
            config.get("scribase_url").map(String::as_str),
            Some("https://scribase.internal.test")
        );
        // the other two still fall back to their own defaults independently.
        assert_eq!(
            config.get("rally_url").map(String::as_str),
            Some("https://vcpeer.com")
        );
    }

    #[test]
    fn default_adapter_url_only_covers_the_three_own_product_urls() {
        assert_eq!(
            default_adapter_url("scribase_url"),
            Some("https://api.scribase.com")
        );
        assert_eq!(default_adapter_url("rally_url"), Some("https://vcpeer.com"));
        assert_eq!(
            default_adapter_url("menivor_url"),
            Some("https://api.menivor.com")
        );
        assert_eq!(default_adapter_url("relay_url"), None);
        assert_eq!(default_adapter_url("searxng_url"), None);
        assert_eq!(default_adapter_url("contact_email"), None);
        assert_eq!(default_adapter_url("scribase_project_domain"), None);
        assert_eq!(default_adapter_url("unknown_key"), None);
    }
}
