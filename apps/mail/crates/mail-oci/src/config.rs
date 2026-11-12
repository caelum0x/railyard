//! Credentials and endpoints. Environment first, `~/.oci/config` second.

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};

use crate::error::OciError;

/// Everything needed to sign requests and address the regional endpoints.
#[derive(Clone)]
pub struct OciConfig {
    pub tenancy: String,
    pub user: String,
    pub fingerprint: String,
    /// PEM-encoded RSA private key (PKCS#1 or PKCS#8). Never printed.
    pub key_pem: String,
    pub region: String,
    /// Compartment that owns email domains and senders. Suppressions are
    /// always tenancy-scoped regardless of this value.
    pub compartment: String,
    /// `oraclecloud.com` for commercial realms.
    pub second_level_domain: String,
}

impl fmt::Debug for OciConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OciConfig")
            .field("tenancy", &redact(&self.tenancy))
            .field("user", &redact(&self.user))
            .field("fingerprint", &self.fingerprint)
            .field("key_pem", &"<redacted>")
            .field("region", &self.region)
            .field("compartment", &redact(&self.compartment))
            .finish()
    }
}

fn redact(ocid: &str) -> String {
    if ocid.len() <= 24 {
        return ocid.to_owned();
    }
    format!("{}…{}", &ocid[..20], &ocid[ocid.len() - 4..])
}

fn env_opt(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

fn expand_home(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME") {
            return Path::new(&home).join(rest);
        }
    }
    PathBuf::from(path)
}

/// Minimal INI reader for the OCI CLI config file: `[profile]` sections,
/// `key=value` lines, `#`/`;` comments.
fn read_profile(path: &Path, profile: &str) -> Result<HashMap<String, String>, OciError> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| OciError::Config(format!("cannot read {}: {e}", path.display())))?;
    let mut current = String::from("DEFAULT");
    let mut out = HashMap::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some(section) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            current = section.trim().to_owned();
            continue;
        }
        if current != profile {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            out.insert(k.trim().to_lowercase(), v.trim().to_owned());
        }
    }
    if out.is_empty() {
        return Err(OciError::Config(format!(
            "profile [{profile}] not found in {}",
            path.display()
        )));
    }
    Ok(out)
}

impl OciConfig {
    /// `OCI_*` variables win; anything missing is filled from the CLI config
    /// file so the same credentials work for both tools.
    pub fn from_env() -> Result<Self, OciError> {
        let file_vals = {
            let path = env_opt("OCI_CONFIG_FILE")
                .map(|p| expand_home(&p))
                .unwrap_or_else(|| expand_home("~/.oci/config"));
            let profile = env_opt("OCI_PROFILE").unwrap_or_else(|| "DEFAULT".into());
            if path.exists() {
                read_profile(&path, &profile).unwrap_or_default()
            } else {
                HashMap::new()
            }
        };
        let pick = |env: &str, key: &str| -> Result<String, OciError> {
            env_opt(env)
                .or_else(|| file_vals.get(key).cloned())
                .ok_or_else(|| {
                    OciError::Config(format!("{env} is not set and ~/.oci/config has no `{key}`"))
                })
        };
        let tenancy = pick("OCI_TENANCY", "tenancy")?;
        let user = pick("OCI_USER", "user")?;
        let fingerprint = pick("OCI_FINGERPRINT", "fingerprint")?;
        let region = pick("OCI_REGION", "region")?;
        let key_file = expand_home(&pick("OCI_KEY_FILE", "key_file")?);
        let key_pem = std::fs::read_to_string(&key_file).map_err(|e| {
            OciError::Key(format!("cannot read key file {}: {e}", key_file.display()))
        })?;
        if !key_pem.contains("PRIVATE KEY") {
            return Err(OciError::Key(format!(
                "{} is not a PEM private key",
                key_file.display()
            )));
        }
        let compartment = env_opt("OCI_COMPARTMENT").unwrap_or_else(|| tenancy.clone());
        Ok(OciConfig {
            tenancy,
            user,
            fingerprint,
            key_pem,
            region,
            compartment,
            second_level_domain: env_opt("OCI_SECOND_LEVEL_DOMAIN")
                .unwrap_or_else(|| "oraclecloud.com".into()),
        })
    }

    /// `tenancy/user/fingerprint`, the `keyId` of every signature.
    pub fn key_id(&self) -> String {
        format!("{}/{}/{}", self.tenancy, self.user, self.fingerprint)
    }

    /// Email Delivery control plane host.
    pub fn email_host(&self) -> String {
        format!(
            "ctrl.email.{}.oci.{}",
            self.region, self.second_level_domain
        )
    }

    /// Limits service host.
    pub fn limits_host(&self) -> String {
        format!("limits.{}.oci.{}", self.region, self.second_level_domain)
    }

    /// SMTP submission host for this region (port 587 STARTTLS).
    pub fn smtp_host(&self) -> String {
        format!(
            "smtp.email.{}.oci.{}",
            self.region, self.second_level_domain
        )
    }
}
