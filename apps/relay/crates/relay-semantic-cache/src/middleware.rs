//! The axum layer. On a cacheable chat request it embeds the prompt and, on
//! a hit, answers from the cache without running any inner layer (no hold,
//! no provider call, no charge). On a miss it forwards the request and stores
//! a successful JSON answer. Every failure of the cache itself fails open.
//!
//! Callers opt out per request with `x-relay-cache: bypass` or
//! `cache-control: no-cache` / `no-store`.

use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use http_body_util::BodyExt;
use serde_json::Value;

use crate::{cacheable, now_ms, SemanticCache};

/// Reported on every request the layer considered: `hit`, `miss` or `bypass`.
pub const CACHE_HEADER: &str = "x-relay-cache";
/// The similarity of a hit.
pub const SIMILARITY_HEADER: &str = "x-relay-cache-similarity";

/// Resolves the tenant (e.g. `organization/workspace`) of an authenticated request.
pub type TenantFn = Arc<dyn Fn(&Request) -> Option<String> + Send + Sync>;

/// Shared state of the layer.
#[derive(Clone)]
pub struct SemanticCacheState {
    pub cache: Arc<SemanticCache>,
    pub tenant: TenantFn,
}

fn is_chat_path(path: &str) -> bool {
    path.ends_with("/chat/completions")
}

fn opted_out(req: &Request) -> bool {
    let h = |name: header::HeaderName| {
        req.headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_ascii_lowercase)
    };
    let bypass = req
        .headers()
        .get(CACHE_HEADER)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("bypass") || v.eq_ignore_ascii_case("off"));
    let no_cache =
        h(header::CACHE_CONTROL).is_some_and(|v| v.contains("no-cache") || v.contains("no-store"));
    bypass || no_cache
}

fn tagged(mut resp: Response, value: &'static str) -> Response {
    resp.headers_mut()
        .insert(CACHE_HEADER, HeaderValue::from_static(value));
    resp
}

/// `axum::middleware::from_fn_with_state(state, semantic_cache_middleware)`.
pub async fn semantic_cache_middleware(
    State(state): State<SemanticCacheState>,
    req: Request,
    next: Next,
) -> Response {
    if req.method() != Method::POST || !is_chat_path(req.uri().path()) {
        return next.run(req).await;
    }
    if opted_out(&req) {
        return tagged(next.run(req).await, "bypass");
    }
    let Some(tenant) = (state.tenant)(&req) else {
        // Unauthenticated deployments have no tenant to isolate by: never share.
        return next.run(req).await;
    };
    let (parts, body) = req.into_parts();
    let bytes: Bytes = match http_body_util::Limited::new(body, state.cache.config.max_body_bytes)
        .collect()
        .await
    {
        Ok(c) => c.to_bytes(),
        Err(_) => {
            return (
                StatusCode::PAYLOAD_TOO_LARGE,
                "The request body is larger than this gateway accepts.",
            )
                .into_response();
        }
    };
    let rebuilt = || Request::from_parts(parts.clone(), Body::from(bytes.clone()));
    let Some(key) = serde_json::from_slice::<Value>(&bytes)
        .ok()
        .as_ref()
        .and_then(cacheable)
    else {
        return next.run(rebuilt()).await;
    };
    // A caller that explicitly asked for non-deterministic output (e.g.
    // Menivor's /tools generators at temperature 0.9, for creative variety)
    // never has its request looked up or its answer stored: this cache
    // only reuses answers the caller treats as reproducible. Below the
    // threshold, or when temperature is unset, behavior is unchanged.
    if key
        .temperature
        .is_some_and(|t| t > state.cache.config.max_temperature)
    {
        return next.run(rebuilt()).await;
    }
    let embedding = match state.cache.embed(&key.prompt).await {
        Ok(e) => e,
        Err(e) => {
            tracing::warn!(error = %e, "semantic cache: embedding failed; serving uncached");
            return next.run(rebuilt()).await;
        }
    };
    match state
        .cache
        .lookup(&tenant, &key.scope, &embedding, now_ms())
        .await
    {
        Ok(Some(hit)) => {
            let mut resp = axum::Json(hit.response).into_response();
            if let Ok(v) = HeaderValue::from_str(&format!("{:.4}", hit.similarity)) {
                resp.headers_mut().insert(SIMILARITY_HEADER, v);
            }
            return tagged(resp, "hit");
        }
        Ok(None) => {}
        Err(e) => tracing::warn!(error = %e, "semantic cache: lookup failed; serving uncached"),
    }
    let resp = next.run(rebuilt()).await;
    let is_json = resp
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("json"));
    if resp.status() != StatusCode::OK || !is_json {
        return tagged(resp, "miss");
    }
    let (rparts, rbody) = resp.into_parts();
    let rbytes = match http_body_util::Limited::new(rbody, state.cache.config.max_body_bytes)
        .collect()
        .await
    {
        Ok(c) => c.to_bytes(),
        Err(_) => {
            tracing::warn!("semantic cache: response too large to buffer");
            return (
                StatusCode::BAD_GATEWAY,
                "The upstream response could not be read.",
            )
                .into_response();
        }
    };
    if let Ok(answer) = serde_json::from_slice::<Value>(&rbytes) {
        if let Err(e) = state
            .cache
            .insert(&tenant, &key.scope, embedding, answer, now_ms())
            .await
        {
            tracing::warn!(error = %e, "semantic cache: store failed");
        }
    }
    tagged(Response::from_parts(rparts, Body::from(rbytes)), "miss")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CacheConfig, LocalEmbedder, MemoryVectorStore};
    use axum::routing::post;
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tower::ServiceExt;

    fn app(calls: Arc<AtomicUsize>) -> axum::Router {
        let cache = SemanticCache::new(
            Arc::new(LocalEmbedder::default()),
            Arc::new(MemoryVectorStore::new(100)),
            CacheConfig {
                threshold: 0.9,
                ..CacheConfig::default()
            },
        );
        let state = SemanticCacheState {
            cache: Arc::new(cache),
            tenant: Arc::new(|r: &Request| {
                r.headers()
                    .get("x-tenant")
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_string)
            }),
        };
        axum::Router::new()
            .route(
                "/openai/v1/chat/completions",
                post(move |axum::Json(body): axum::Json<Value>| {
                    let calls = calls.clone();
                    async move {
                        let n = calls.fetch_add(1, Ordering::SeqCst) + 1;
                        axum::Json(json!({ "id": format!("c{n}"), "echo": body["messages"][0]["content"] }))
                    }
                }),
            )
            .layer(axum::middleware::from_fn_with_state(state, semantic_cache_middleware))
    }

    async fn ask(
        app: &axum::Router,
        tenant: Option<&str>,
        text: &str,
        extra: Option<(&str, &str)>,
    ) -> (String, Value) {
        ask_with_system(app, tenant, None, text, extra).await
    }

    async fn ask_with_system(
        app: &axum::Router,
        tenant: Option<&str>,
        system: Option<&str>,
        text: &str,
        extra: Option<(&str, &str)>,
    ) -> (String, Value) {
        let mut b = Request::builder()
            .method("POST")
            .uri("/openai/v1/chat/completions")
            .header("content-type", "application/json");
        if let Some(t) = tenant {
            b = b.header("x-tenant", t);
        }
        if let Some((k, v)) = extra {
            b = b.header(k, v);
        }
        let mut messages = Vec::new();
        if let Some(s) = system {
            messages.push(json!({ "role": "system", "content": s }));
        }
        messages.push(json!({ "role": "user", "content": text }));
        let body = json!({ "model": "m", "temperature": 0, "messages": messages });
        let resp = app
            .clone()
            .oneshot(b.body(Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
        let tag = resp
            .headers()
            .get(CACHE_HEADER)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("none")
            .to_string();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        (tag, serde_json::from_slice(&bytes).unwrap())
    }

    #[tokio::test]
    async fn a_large_static_system_prompt_never_collapses_unrelated_questions() {
        // Real repro: Kamiko's ~500-token persona dwarfing a few-word user
        // turn used to cosine-match unrelated questions at 0.996+ and serve
        // the same frozen answer to all of them. Each must now miss and get
        // its own real answer.
        let calls = Arc::new(AtomicUsize::new(0));
        let app = app(calls.clone());
        let persona =
            "You are Kamiko, a glitchy vtuber persona who reacts live to chat. ".repeat(10);
        let (t1, a1) = ask_with_system(
            &app,
            Some("kamiko"),
            Some(&persona),
            "What color is the sky?",
            None,
        )
        .await;
        let (t2, a2) = ask_with_system(
            &app,
            Some("kamiko"),
            Some(&persona),
            "Tell me a joke about cats.",
            None,
        )
        .await;
        let (t3, a3) = ask_with_system(
            &app,
            Some("kamiko"),
            Some(&persona),
            "Recommend a movie.",
            None,
        )
        .await;
        assert_eq!(t1, "miss");
        assert_eq!(
            t2, "miss",
            "a different question under the same persona must never hit a prior unrelated answer"
        );
        assert_eq!(
            t3, "miss",
            "a different question under the same persona must never hit a prior unrelated answer"
        );
        assert_eq!(
            (a1["id"].as_str(), a2["id"].as_str(), a3["id"].as_str()),
            (Some("c1"), Some("c2"), Some("c3"))
        );
        assert_eq!(
            calls.load(Ordering::SeqCst),
            3,
            "every distinct question under a big system prompt must reach the inner layer"
        );
        // The exact same question again, same persona, DOES hit: legitimate
        // caching for this tenant is not broken by the fix.
        let (t4, a4) = ask_with_system(
            &app,
            Some("kamiko"),
            Some(&persona),
            "What color is the sky?",
            None,
        )
        .await;
        assert_eq!((t4.as_str(), a4["id"].as_str()), ("hit", Some("c1")));
    }

    /// Build a single-`user`-message request the way Menivor's `/tools`
    /// generators actually do: no `system` message at all, a long static
    /// instruction block and the varying topic both folded into the one
    /// `user` turn, at a high `temperature` for creative variety.
    fn menivor_style_request(tenant: &str, topic: &str, temperature: f64) -> Request {
        let boilerplate = "Write 10 different opening hooks for a TikTok video. Tone: bold. Each hook is at most 90 characters and uses a different angle: curiosity gap, bold claim, mistake callout, POV, question, before/after, list tease, contrarian take, relatable pain, direct call-out of the viewer. Write in English. Never invent statistics, prices, awards, reviews or customer names. No emoji. Do not wrap lines in quotes. The video is about the topic between the tags below.";
        let content = format!("{boilerplate} <topic>{topic}</topic>");
        let body = json!({ "model": "m", "temperature": temperature, "messages": [{ "role": "user", "content": content }] });
        Request::builder()
            .method("POST")
            .uri("/openai/v1/chat/completions")
            .header("content-type", "application/json")
            .header("x-tenant", tenant)
            .body(Body::from(body.to_string()))
            .unwrap()
    }

    #[tokio::test]
    async fn a_high_temperature_single_message_call_never_collapses_unrelated_topics() {
        // Real repro, Menivor's /tools free generators: no `system` message
        // to exclude (unlike Kamiko), so the long static instruction block
        // dominates the embedded text the same way a system prompt once
        // did. Gating on the caller's own `temperature: 0.9` (asking for
        // creative, non-repeatable output) must stop this cache from ever
        // answering one topic with another topic's cached hooks.
        let calls = Arc::new(AtomicUsize::new(0));
        let app = app(calls.clone());
        let r1 = app
            .clone()
            .oneshot(menivor_style_request(
                "menivor",
                "a subscription box for rare houseplants",
                0.9,
            ))
            .await
            .unwrap();
        let tag1 = r1
            .headers()
            .get(CACHE_HEADER)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("none")
            .to_string();
        let body1 = r1.into_body().collect().await.unwrap().to_bytes();
        let answer1: Value = serde_json::from_slice(&body1).unwrap();

        let r2 = app
            .clone()
            .oneshot(menivor_style_request(
                "menivor",
                "an AI-powered dog leash that tracks walks",
                0.9,
            ))
            .await
            .unwrap();
        let tag2 = r2
            .headers()
            .get(CACHE_HEADER)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("none")
            .to_string();
        let body2 = r2.into_body().collect().await.unwrap().to_bytes();
        let answer2: Value = serde_json::from_slice(&body2).unwrap();

        assert_eq!(tag1, "none", "a high-temperature request is never tagged as cached (skips the layer's hit/miss bookkeeping entirely)");
        assert_eq!(tag2, "none");
        assert_ne!(
            answer1["id"], answer2["id"],
            "two unrelated topics at temperature 0.9 must each reach the inner layer and get their own answer, never a stale cached one"
        );
        assert_eq!(
            calls.load(Ordering::SeqCst),
            2,
            "neither call may be served from the cache"
        );

        // The same false-hit shape, found while fixing this, on Menivor's
        // own backend features at the temperatures they actually use today
        // (appaudit/rewrite.py: 0.6, applisting/hookscript.py and
        // adclone/relay_writer.py: 0.7) -- both must also miss, not just
        // the headline 0.9 case.
        let r5 = app.clone().oneshot(menivor_style_request("menivor-rewrite", "a subscription box for rare houseplants", 0.6)).await.unwrap();
        let tag5 = r5.headers().get(CACHE_HEADER).and_then(|v| v.to_str().ok()).unwrap_or("none").to_string();
        let r6 = app.clone().oneshot(menivor_style_request("menivor-rewrite", "an AI-powered dog leash that tracks walks", 0.6)).await.unwrap();
        let tag6 = r6.headers().get(CACHE_HEADER).and_then(|v| v.to_str().ok()).unwrap_or("none").to_string();
        assert_eq!((tag5.as_str(), tag6.as_str()), ("none", "none"), "0.6 (rewrite.py's real temperature) must also bypass the cache");
        let r7 = app.clone().oneshot(menivor_style_request("menivor-hookscript", "a subscription box for rare houseplants", 0.7)).await.unwrap();
        let tag7 = r7.headers().get(CACHE_HEADER).and_then(|v| v.to_str().ok()).unwrap_or("none").to_string();
        assert_eq!(tag7, "none", "0.7 (hookscript.py/adclone's real temperature) must also bypass the cache");
        assert_eq!(calls.load(Ordering::SeqCst), 5);

        // The same shape at a low temperature still caches normally, so the
        // fix is specific to non-deterministic calls, not a blanket
        // regression for every single-`user`-message tenant.
        let r3 = app
            .clone()
            .oneshot(menivor_style_request(
                "menivor-cold",
                "a subscription box for rare houseplants",
                0.2,
            ))
            .await
            .unwrap();
        let tag3 = r3
            .headers()
            .get(CACHE_HEADER)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("none")
            .to_string();
        assert_eq!(tag3, "miss");
        let r4 = app
            .clone()
            .oneshot(menivor_style_request(
                "menivor-cold",
                "a subscription box for rare houseplants",
                0.2,
            ))
            .await
            .unwrap();
        let tag4 = r4
            .headers()
            .get(CACHE_HEADER)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("none")
            .to_string();
        assert_eq!(
            tag4, "hit",
            "the exact same low-temperature request still hits"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 6);
    }

    #[tokio::test]
    async fn tenants_with_short_or_no_system_prompt_still_cache_normally() {
        let calls = Arc::new(AtomicUsize::new(0));
        let app = app(calls.clone());
        // No system prompt at all.
        let (t1, a1) = ask(&app, Some("plain"), "What is the capital of France?", None).await;
        assert_eq!((t1.as_str(), a1["id"].as_str()), ("miss", Some("c1")));
        let (t2, a2) = ask(&app, Some("plain"), "what is the capital of france", None).await;
        assert_eq!((t2.as_str(), a2["id"].as_str()), ("hit", Some("c1")));
        // Short system prompt: a reworded question still hits.
        let (t3, a3) = ask_with_system(
            &app,
            Some("short"),
            Some("Be concise."),
            "What is the capital of France?",
            None,
        )
        .await;
        assert_eq!((t3.as_str(), a3["id"].as_str()), ("miss", Some("c2")));
        let (t4, a4) = ask_with_system(
            &app,
            Some("short"),
            Some("Be concise."),
            "what is the capital of france",
            None,
        )
        .await;
        assert_eq!((t4.as_str(), a4["id"].as_str()), ("hit", Some("c2")));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn second_similar_question_is_served_from_cache_per_tenant() {
        let calls = Arc::new(AtomicUsize::new(0));
        let app = app(calls.clone());
        let (t1, a1) = ask(&app, Some("acme"), "What is the capital of France?", None).await;
        assert_eq!((t1.as_str(), a1["id"].as_str()), ("miss", Some("c1")));
        let (t2, a2) = ask(&app, Some("acme"), "what is the capital of france", None).await;
        assert_eq!((t2.as_str(), a2["id"].as_str()), ("hit", Some("c1")));
        assert_eq!(
            calls.load(Ordering::SeqCst),
            1,
            "a hit never reaches the inner layers"
        );
        // Another tenant never sees acme's answer.
        let (t3, a3) = ask(&app, Some("globex"), "What is the capital of France?", None).await;
        assert_eq!((t3.as_str(), a3["id"].as_str()), ("miss", Some("c2")));
        // Opt-out and unauthenticated requests go straight through.
        let (t4, _) = ask(
            &app,
            Some("acme"),
            "What is the capital of France?",
            Some(("x-relay-cache", "bypass")),
        )
        .await;
        assert_eq!(t4, "bypass");
        let (t5, _) = ask(&app, None, "What is the capital of France?", None).await;
        assert_eq!(t5, "none");
        assert_eq!(calls.load(Ordering::SeqCst), 4);
    }
}
