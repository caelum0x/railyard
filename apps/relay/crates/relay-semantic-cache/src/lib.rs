//! # relay-semantic-cache
//!
//! A response cache keyed by meaning rather than bytes. A chat request is
//! split into a **scope** (a hash of everything that shapes the answer except
//! the conversation: model, sampling parameters, tools, response format) and a
//! **prompt** (the conversation text). The prompt is embedded; a stored answer
//! is reused when it has the same tenant and scope and its prompt embedding is
//! at least `threshold` cosine-similar, and it has not expired.
//!
//! * [`Embedder`]: [`LocalEmbedder`] (deterministic hashed n-grams, no network,
//!   no model download) or [`HttpEmbedder`] (any OpenAI-compatible
//!   `/embeddings` route, Relay's own included).
//! * [`VectorStore`]: [`MemoryVectorStore`] or [`PgVectorStore`] (pgvector on
//!   Scribase or any Postgres with the `vector` extension).
//! * Tenancy: every read and write carries the tenant; nothing crosses it.
//! * TTL: every entry expires; expired entries never match and are purged.
//! * Non-determinism: a request with `temperature` above `max_temperature`
//!   is never looked up or stored (see [`CacheConfig::max_temperature`]) —
//!   real-world case: Menivor's `/tools` free generators (and, found while
//!   fixing this, three of Menivor's own backend features routed through
//!   the same gateway call: `appaudit/rewrite.py` at 0.6,
//!   `applisting/hookscript.py` and `adclone/relay_writer.py` at 0.7) send
//!   a single `user` message that mixes a long static instruction block
//!   with a short variable topic/facts section, asking for sampling
//!   variety at a non-zero temperature. With no `system` message to
//!   exclude, the whole blob is embedded, the static instructions dominate
//!   the vector, and two unrelated inputs for the same feature cosine-match
//!   at 0.95+ — past the default threshold — so one caller's answer gets
//!   served back to another caller for their own, unrelated input. The
//!   embedding-side fix (excluding `system`/`developer` text, see
//!   `request.rs`) cannot help a caller that never sends a `system`
//!   message at all; gating on the sampling temperature the caller already
//!   set to ask for non-repeatable output catches this and any future
//!   caller with the same shape, without touching callers that either omit
//!   `temperature` entirely (Kamiko's persona chat, Bidstage's structured
//!   extraction) or set it low (CalDesk at 0.2) and rely on this cache for
//!   real.
//!
//! [`middleware`] is the axum layer the gateway mounts.

pub mod embed;
pub mod middleware;
pub mod request;
pub mod setup;
pub mod store;

use std::sync::Arc;

use serde_json::Value;

pub use embed::{Embedder, HttpEmbedder, LocalEmbedder};
pub use request::{cacheable, CacheableRequest};
pub use store::{CacheEntry, MemoryVectorStore, PgVectorStore, VectorStore};

/// Why a cache step failed (the middleware fails open on any of these).
#[derive(Debug, thiserror::Error)]
pub enum CacheError {
    #[error("embedding failed: {0}")]
    Embedding(String),
    #[error("vector store failed: {0}")]
    Store(String),
    #[error("invalid semantic cache configuration: {0}")]
    Config(String),
}

/// Tunables.
#[derive(Debug, Clone, PartialEq)]
pub struct CacheConfig {
    /// Minimum cosine similarity for a hit (0..=1).
    pub threshold: f32,
    /// How long an answer may be reused, in milliseconds.
    pub ttl_ms: i64,
    /// Largest request or response body the layer buffers.
    pub max_body_bytes: usize,
    /// A request with an explicit `temperature` above this is never looked
    /// up or stored: the caller asked for non-repeatable, creative output,
    /// which this cache cannot serve correctly (see the module doc for the
    /// real-world false-hit this prevents). A request with no `temperature`
    /// at all is unaffected (treated as before this field existed). Default
    /// 0.5: every confirmed real caller that explicitly sets a non-zero
    /// temperature today does so at 0.6 or above specifically to get
    /// sampling variety (Menivor's own 0.6-0.9 range), so 0.5 catches all
    /// of them without excluding any caller actually relying on reuse.
    pub max_temperature: f32,
}

impl Default for CacheConfig {
    fn default() -> Self {
        Self {
            threshold: 0.95,
            ttl_ms: 3_600_000,
            max_body_bytes: 2 * 1024 * 1024,
            max_temperature: 0.5,
        }
    }
}

impl CacheConfig {
    /// `RELAY_SEMANTIC_CACHE_THRESHOLD`, `RELAY_SEMANTIC_CACHE_TTL_S` and
    /// `RELAY_SEMANTIC_CACHE_MAX_TEMPERATURE` over the defaults.
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self, CacheError> {
        let mut cfg = Self::default();
        if let Some(raw) = get("RELAY_SEMANTIC_CACHE_THRESHOLD") {
            let t: f32 = raw
                .trim()
                .parse()
                .map_err(|_| CacheError::Config(format!("threshold {raw:?} is not a number")))?;
            if !(0.5..=1.0).contains(&t) {
                return Err(CacheError::Config(
                    "threshold must be between 0.5 and 1.0".into(),
                ));
            }
            cfg.threshold = t;
        }
        if let Some(raw) = get("RELAY_SEMANTIC_CACHE_TTL_S") {
            let s: i64 = raw.trim().parse().map_err(|_| {
                CacheError::Config(format!("ttl {raw:?} is not a whole number of seconds"))
            })?;
            if s <= 0 {
                return Err(CacheError::Config("ttl must be positive".into()));
            }
            cfg.ttl_ms = s.saturating_mul(1000);
        }
        if let Some(raw) = get("RELAY_SEMANTIC_CACHE_MAX_TEMPERATURE") {
            let t: f32 = raw.trim().parse().map_err(|_| {
                CacheError::Config(format!("max_temperature {raw:?} is not a number"))
            })?;
            if !(0.0..=2.0).contains(&t) {
                return Err(CacheError::Config(
                    "max_temperature must be between 0.0 and 2.0".into(),
                ));
            }
            cfg.max_temperature = t;
        }
        Ok(cfg)
    }
}

/// A reused answer.
#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub response: Value,
    pub similarity: f32,
}

/// The cache: an embedder, a store and the tunables.
#[derive(Clone)]
pub struct SemanticCache {
    pub embedder: Arc<dyn Embedder>,
    pub store: Arc<dyn VectorStore>,
    pub config: CacheConfig,
}

impl SemanticCache {
    pub fn new(embedder: Arc<dyn Embedder>, store: Arc<dyn VectorStore>, config: CacheConfig) -> Self {
        Self { embedder, store, config }
    }

    /// Embed a prompt once (reused for the lookup and the later insert).
    pub async fn embed(&self, prompt: &str) -> Result<Vec<f32>, CacheError> {
        let v = self.embedder.embed(prompt).await?;
        Ok(normalize(v))
    }

    /// The closest live answer of this tenant and scope, if similar enough.
    pub async fn lookup(&self, tenant: &str, scope: &str, embedding: &[f32], now_ms: i64) -> Result<Option<Hit>, CacheError> {
        let best = self.store.nearest(tenant, scope, embedding, now_ms).await?;
        Ok(best.filter(|(sim, _)| *sim >= self.config.threshold).map(|(similarity, response)| Hit { response, similarity }))
    }

    /// Store an answer for `ttl_ms` from `now_ms`.
    pub async fn insert(
        &self,
        tenant: &str,
        scope: &str,
        embedding: Vec<f32>,
        response: Value,
        now_ms: i64,
    ) -> Result<(), CacheError> {
        self.store
            .insert(CacheEntry {
                tenant: tenant.to_string(),
                scope: scope.to_string(),
                embedding,
                response,
                created_at_ms: now_ms,
                expires_at_ms: now_ms.saturating_add(self.config.ttl_ms),
            })
            .await
    }
}

/// Unit-length copy of a vector (a zero vector stays zero).
pub fn normalize(v: Vec<f32>) -> Vec<f32> {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm == 0.0 || !norm.is_finite() {
        return v;
    }
    v.into_iter().map(|x| x / norm).collect()
}

/// Cosine similarity of two vectors (0 when the lengths differ or one is zero).
pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    let na = a.iter().map(|x| x * x).sum::<f32>().sqrt();
    let nb = b.iter().map(|x| x * x).sum::<f32>().sqrt();
    if na == 0.0 || nb == 0.0 {
        0.0
    } else {
        dot / (na * nb)
    }
}

/// Milliseconds since the Unix epoch.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn cache(threshold: f32) -> SemanticCache {
        SemanticCache::new(
            Arc::new(LocalEmbedder::default()),
            Arc::new(MemoryVectorStore::new(1000)),
            CacheConfig {
                threshold,
                ttl_ms: 1000,
                ..CacheConfig::default()
            },
        )
    }

    #[tokio::test]
    async fn a_reworded_question_hits_and_an_unrelated_one_misses() {
        let c = cache(0.8);
        let e = c.embed("What is the capital city of France?").await.unwrap();
        c.insert("org/ws", "s", e, json!({"answer": "Paris"}), 0).await.unwrap();
        let near = c.embed("what is the capital city of france").await.unwrap();
        let hit = c.lookup("org/ws", "s", &near, 10).await.unwrap().expect("reworded question hits");
        assert_eq!(hit.response["answer"], "Paris");
        assert!(hit.similarity >= 0.8);
        let far = c.embed("Write a haiku about database indexes").await.unwrap();
        assert!(c.lookup("org/ws", "s", &far, 10).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn tenants_scopes_and_ttl_isolate_entries() {
        let c = cache(0.9);
        let e = c.embed("hello there").await.unwrap();
        c.insert("a", "s", e.clone(), json!(1), 0).await.unwrap();
        assert!(c.lookup("b", "s", &e, 1).await.unwrap().is_none(), "other tenant");
        assert!(c.lookup("a", "t", &e, 1).await.unwrap().is_none(), "other scope");
        assert!(c.lookup("a", "s", &e, 999).await.unwrap().is_some());
        assert!(c.lookup("a", "s", &e, 1000).await.unwrap().is_none(), "expired at ttl");
    }

    #[test]
    fn config_reads_and_validates_the_environment() {
        let cfg = CacheConfig::from_lookup(|k| match k {
            "RELAY_SEMANTIC_CACHE_THRESHOLD" => Some("0.9".into()),
            "RELAY_SEMANTIC_CACHE_TTL_S" => Some("60".into()),
            "RELAY_SEMANTIC_CACHE_MAX_TEMPERATURE" => Some("0.6".into()),
            _ => None,
        })
        .unwrap();
        assert_eq!(
            (cfg.threshold, cfg.ttl_ms, cfg.max_temperature),
            (0.9, 60_000, 0.6)
        );
        assert!(CacheConfig::from_lookup(
            |k| (k == "RELAY_SEMANTIC_CACHE_THRESHOLD").then(|| "0.1".into())
        )
        .is_err());
        assert!(CacheConfig::from_lookup(
            |k| (k == "RELAY_SEMANTIC_CACHE_TTL_S").then(|| "-1".into())
        )
        .is_err());
        assert!(CacheConfig::from_lookup(
            |k| (k == "RELAY_SEMANTIC_CACHE_MAX_TEMPERATURE").then(|| "3".into())
        )
        .is_err());
        assert_eq!(CacheConfig::default().max_temperature, 0.5);
    }

    #[test]
    fn cosine_handles_edges() {
        assert_eq!(cosine(&[1.0, 0.0], &[1.0, 0.0]), 1.0);
        assert_eq!(cosine(&[1.0], &[1.0, 0.0]), 0.0);
        assert_eq!(cosine(&[0.0, 0.0], &[1.0, 0.0]), 0.0);
    }
}
