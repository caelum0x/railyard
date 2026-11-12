//! Environment helpers shared by the binary and the service modules.

use anyhow::Context;

pub fn required(name: &str) -> anyhow::Result<String> {
    std::env::var(name).with_context(|| format!("{name} must be set"))
}

pub fn opt(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

pub fn or(name: &str, default: &str) -> String {
    opt(name).unwrap_or_else(|| default.to_string())
}

pub fn flag(name: &str) -> bool {
    matches!(
        opt(name).map(|v| v.to_ascii_lowercase()).as_deref(),
        Some("on" | "true" | "1" | "yes")
    )
}

/// Parse a numeric variable, falling back to `default` when unset.
pub fn parse<T: std::str::FromStr>(name: &str, default: T) -> anyhow::Result<T>
where
    T::Err: std::fmt::Display,
{
    match opt(name) {
        None => Ok(default),
        Some(v) => v
            .parse::<T>()
            .map_err(|e| anyhow::anyhow!("{name}={v}: {e}")),
    }
}
