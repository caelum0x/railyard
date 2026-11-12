//! A TXT record cache for `mail-auth` lookups, seedable from a file so a
//! local test domain's DKIM/SPF/DMARC records resolve without real DNS.

use std::borrow::Borrow;
use std::collections::HashMap;
use std::hash::Hash;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mail_auth_lib::dkim::DomainKey;
use mail_auth_lib::dmarc::DmarcRecord;
use mail_auth_lib::dns::{DnsCache, NoCache, ResolverCache, ToFqdn, TxtRecord, TxtRecordParser};
use mail_auth_lib::spf::SpfRecord;

use crate::error::InboundError;

/// Simple TTL map with interior mutability.
pub struct TtlCache<V> {
    inner: Mutex<HashMap<Box<str>, (V, Instant)>>,
}

impl<V: Clone> Default for TtlCache<V> {
    fn default() -> Self {
        TtlCache {
            inner: Mutex::new(HashMap::new()),
        }
    }
}

impl<V: Clone> ResolverCache<Box<str>, V> for TtlCache<V> {
    fn get<Q>(&self, name: &Q) -> Option<V>
    where
        Box<str>: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        let map = self.inner.lock().ok()?;
        let (value, until) = map.get(name)?;
        (Instant::now() < *until).then(|| value.clone())
    }

    fn remove<Q>(&self, name: &Q) -> Option<V>
    where
        Box<str>: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.inner.lock().ok()?.remove(name).map(|(v, _)| v)
    }

    fn insert(&self, key: Box<str>, value: V, valid_until: Instant) {
        if let Ok(mut map) = self.inner.lock() {
            if map.len() > 50_000 {
                let now = Instant::now();
                map.retain(|_, (_, until)| *until > now);
            }
            map.insert(key, (value, valid_until));
        }
    }
}

/// Cache set handed to `mail-auth`: TXT is cached, the rest is left to hickory.
#[derive(Default)]
pub struct AuthCaches {
    pub txt: TtlCache<TxtRecord>,
}

impl DnsCache for AuthCaches {
    type Txt = TtlCache<TxtRecord>;
    type Mx = NoCache;
    type Ipv4 = NoCache;
    type Ipv6 = NoCache;
    type Ptr = NoCache;

    fn txt(&self) -> Option<&Self::Txt> {
        Some(&self.txt)
    }
    fn mx(&self) -> Option<&Self::Mx> {
        None
    }
    fn ipv4(&self) -> Option<&Self::Ipv4> {
        None
    }
    fn ipv6(&self) -> Option<&Self::Ipv6> {
        None
    }
    fn ptr(&self) -> Option<&Self::Ptr> {
        None
    }
}

/// Parses one override TXT value according to what the name denotes.
fn parse_txt(name: &str, value: &str) -> TxtRecord {
    let bytes = value.as_bytes();
    if name.contains("._domainkey.") {
        TxtRecord::from(DomainKey::parse(bytes))
    } else if name.starts_with("_dmarc.") {
        TxtRecord::from(DmarcRecord::parse(bytes))
    } else {
        TxtRecord::from(SpfRecord::parse(bytes))
    }
}

impl AuthCaches {
    /// Seeds TXT entries from a file of `name TXT value` lines (`#` comments).
    /// Entries live for ten years, so they behave like static zone data.
    pub fn seed_from_file(self: &Arc<Self>, path: &Path) -> Result<usize, InboundError> {
        let text = std::fs::read_to_string(path)?;
        let until = Instant::now() + Duration::from_secs(10 * 365 * 24 * 3600);
        let mut count = 0;
        for (lineno, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut parts = line.splitn(3, char::is_whitespace);
            let (Some(name), Some(kind), Some(value)) = (parts.next(), parts.next(), parts.next()) else {
                return Err(InboundError::Config(format!(
                    "{}:{}: expected `name TXT value`",
                    path.display(),
                    lineno + 1
                )));
            };
            if !kind.eq_ignore_ascii_case("TXT") {
                return Err(InboundError::Config(format!(
                    "{}:{}: only TXT overrides are supported",
                    path.display(),
                    lineno + 1
                )));
            }
            let record = parse_txt(name, value.trim());
            if let TxtRecord::Error(e) = &record {
                return Err(InboundError::Config(format!(
                    "{}:{}: record for {name} does not parse: {e}",
                    path.display(),
                    lineno + 1
                )));
            }
            let fqdn = name.to_lowercase().to_fqdn().into_owned().into_boxed_str();
            self.txt.insert(fqdn, record, until);
            count += 1;
        }
        Ok(count)
    }
}
