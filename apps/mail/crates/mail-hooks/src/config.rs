//! Hook service settings.
//!
//! | Var | Meaning | Default |
//! |-----|---------|---------|
//! | `HOOKS_TIMESTAMP_TOLERANCE_SECS` | accepted clock skew for `webhook-timestamp` | `300` |
//! | `HOOKS_MAX_BODY_BYTES` | request body ceiling | `262144` |

#[derive(Debug, Clone)]
pub struct HooksConfig {
    pub timestamp_tolerance_secs: i64,
    pub max_body_bytes: usize,
}

impl Default for HooksConfig {
    fn default() -> Self {
        Self {
            timestamp_tolerance_secs: 300,
            max_body_bytes: 256 * 1024,
        }
    }
}

impl HooksConfig {
    pub fn from_env() -> Self {
        let d = Self::default();
        Self {
            timestamp_tolerance_secs: parse("HOOKS_TIMESTAMP_TOLERANCE_SECS", d.timestamp_tolerance_secs),
            max_body_bytes: parse("HOOKS_MAX_BODY_BYTES", d.max_body_bytes),
        }
    }
}

fn parse<T: std::str::FromStr>(name: &str, default: T) -> T {
    std::env::var(name)
        .ok()
        .and_then(|v| v.trim().parse::<T>().ok())
        .unwrap_or(default)
}
