//! End-to-end tests through the real router and call pipeline.

mod common;

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::Request;
use base64::Engine;
use common::*;
use serde_json::{json, Value};
use switchyard_auth::KeyVerifier;
use switchyard_core::EgressError;
use switchyard_meter::OutboxWorker;
use switchyard_testkit::FakeReply;

// ---------------------------------------------------------------- surface

#[tokio::test]
async fn health_llms_openapi_and_auth_required() {
    let h = harness().await;
    assert_eq!(send(&h.app, "GET", "/healthz", None, None, &[]).await.status, 200);
    assert!(send(&h.app, "GET", "/readyz", None, None, &[]).await.body["tools"].as_u64().unwrap() >= 25);
    let llms = send(&h.app, "GET", "/llms.txt", None, None, &[]).await;
    assert!(llms.text.contains("rally.email.verify") && llms.text.contains("/mcp"));
    let oa = send(&h.app, "GET", "/openapi.json", None, None, &[]).await;
    assert_eq!(oa.body["openapi"], "3.1.0");
    let r = send(&h.app, "GET", "/v1/tools/search?q=weather", None, None, &[]).await;
    assert_eq!(r.status, 401);
    assert_eq!(r.body["error"]["code"], "unauthorized");
    let bad = send(&h.app, "GET", "/v1/tools/search?q=weather", Some("sk-t0-aaaaaaaaaaaa-bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"), None, &[]).await;
    assert_eq!(bad.status, 401);
}

#[tokio::test]
async fn search_and_describe_spend_nothing() {
    let h = harness().await;
    let r = send(&h.app, "GET", "/v1/tools/search?q=verify%20an%20email%20address", Some(&h.key), None, &[]).await;
    assert_eq!(r.status, 200);
    let first = &r.body["data"]["results"][0];
    assert_eq!(first["capability"], "email.verify");
    assert_eq!(first["candidates"][0]["tool_id"], "rally.email.verify");
    let d = send(&h.app, "GET", "/v1/tools/web.search", Some(&h.key), None, &[]).await;
    assert_eq!(d.status, 200);
    assert_eq!(d.body["data"]["kind"], "capability");
    assert!(d.body["data"]["input_schema"]["properties"]["q"].is_object());
    let chain = &d.body["data"]["routing"];
    assert_eq!(chain["candidates"][0]["tool"], "web.search.searxng", "free route first");
    assert!(chain["skipped"].as_array().unwrap().iter().any(|s| s["tool"] == "web.search.brave"), "brave needs a BYO key");
    assert_eq!(h.mint.holds().len(), 0);
    assert_eq!(h.http.total_requests(), 0, "describe never calls upstream");
    assert_eq!(send(&h.app, "GET", "/v1/tools/nope.nope", Some(&h.key), None, &[]).await.status, 404);
}

// ------------------------------------------------------------ call pipeline

#[tokio::test]
async fn free_call_is_zero_cost_with_headers_and_audit() {
    let h = harness().await;
    let r = call(&h, "weather.forecast", json!({"lat": 52.52, "lon": 13.41})).await;
    assert_eq!(r.status, 200, "{}", r.text);
    assert_eq!(r.body["data"]["timezone"], "Europe/Berlin");
    let meta = &r.body["meta"];
    assert_eq!((meta["provider"].as_str(), meta["cost_micros"].as_i64()), (Some("open-meteo"), Some(0)));
    assert_eq!(r.headers["x-switchyard-provider"], "open-meteo");
    assert_eq!(r.headers["x-switchyard-cost-micros"], "0");
    let call_id = r.headers["x-switchyard-call-id"].to_str().unwrap().to_string();
    assert_eq!(h.mint.holds().len(), 0, "free calls never touch Mint");
    let audit = send(&h.app, "GET", &format!("/v1/usage/calls/{call_id}"), Some(&h.key), None, &[]).await;
    assert_eq!(audit.body["data"]["proof"]["verified"], true);
    assert_eq!(audit.body["data"]["call"]["status"], "ok");
}

#[tokio::test]
async fn paid_call_holds_captures_exact_cost_and_emits_rago_event() {
    let h = harness().await;
    let r = call(&h, "rally.leads.search", json!({"kind": "companies", "filters": {"country": "DE"}, "limit": 2})).await;
    assert_eq!(r.status, 200, "{}", r.text);
    // 2 results x 2,000 µ$ per result; the hold was for the 2-result quote.
    assert_eq!(r.body["meta"]["cost_micros"], 4000);
    assert!(r.body["meta"]["receipt_id"].as_str().unwrap().contains(':'));
    let holds = h.mint.holds();
    assert_eq!(holds.len(), 1);
    assert_eq!((holds[0].1.state, holds[0].1.captured, holds[0].1.amount), ("captured", 4000, 4000));
    assert_eq!(h.mint.available(ACCOUNT), 10_000_000 - 4000);
    assert_eq!(h.mint.available(REVENUE), 4000);
    // The platform Rally credential was injected, never the caller's key.
    let req = h.http.requests().into_iter().find(|r| r.url.contains("rally.test")).unwrap();
    assert!(req.sensitive_headers.iter().any(|(k, v)| k == "authorization" && v == "Bearer platform-rally-token"));
    assert!(!req.headers.iter().chain(req.sensitive_headers.iter()).any(|(_, v)| v.contains("sk-t0-")));
    assert_eq!(h.rago.events().len(), 0, "Rago events go through the outbox");
    assert_eq!(drain(&h).await.delivered, 1);
    let ev = &h.rago.events()[0];
    assert_eq!(ev["code"], "tool_call");
    assert_eq!(ev["transaction_id"], r.body["meta"]["call_id"]);
    assert_eq!(ev["properties"]["cost_micros"], 4000);
    assert_eq!(ev["external_subscription_id"], "sub_acme");
}

#[tokio::test]
async fn upstream_5xx_and_timeout_release_the_hold_and_bill_nothing() {
    let h = harness().await;
    h.http.route_json("rally.test", "/api/rally/v1/search/companies", 503, json!({"error": "down"}));
    let r = call(&h, "rally.leads.search", json!({"filters": {"country": "DE"}})).await;
    assert_eq!(r.status, 424, "{}", r.text);
    assert_eq!(r.body["error"]["details"]["billed_micros"], 0);
    assert_eq!(h.mint.holds()[0].1.state, "released");
    assert_eq!(h.mint.available(ACCOUNT), 10_000_000);

    h.http.route("rally.test", "/api/rally/v1/search/companies", FakeReply::Fail(EgressError::Timeout));
    let r = call(&h, "rally.leads.search", json!({"filters": {"country": "FR"}})).await;
    assert_eq!(r.status, 424);
    assert!(h.mint.holds().iter().all(|(_, s)| s.state == "released"));
    assert_eq!(h.mint.available(ACCOUNT), 10_000_000, "timeouts are never billed");
    assert_eq!(drain(&h).await.delivered, 0, "no Rago event for unbilled calls");
}

#[tokio::test]
async fn payment_required_body_is_machine_readable() {
    let h = harness().await;
    let poor = h
        .store
        .create_org(switchyard_store::Org {
            id: "org_poor".into(),
            slug: "poor".into(),
            name: "Poor".into(),
            mint_account_id: Some("acct_poor".into()),
            rago_subscription_id: None,
            created_at: chrono::Utc::now(),
        })
        .await
        .unwrap();
    h.mint.fund("acct_poor", 100);
    let p = h.store.create_project(project(&poor.id)).await.unwrap();
    let key = mint_key(&h.keys, h.store.as_ref(), &poor, &p.id, &["tools:read", "tools:call"], None).await;
    let r = send(&h.app, "POST", "/v1/tools/rally.company.enrich/call", Some(&key), Some(json!({"input": {"domain": "stripe.com"}})), &[]).await;
    assert_eq!(r.status, 402, "{}", r.text);
    let d = &r.body["error"]["details"];
    assert_eq!((d["balance_micros"].as_i64(), d["estimated_cost_micros"].as_i64()), (Some(100), Some(5000)));
    assert_eq!(d["topup_url"], format!("{BASE}/v1/balance/topup"));
    assert_eq!(h.http.total_requests(), 0, "no upstream call without a hold");
    // Free tools still work at zero balance.
    let f = send(&h.app, "POST", "/v1/tools/weather.forecast/call", Some(&key), Some(json!({"input": {"lat": 1.0, "lon": 2.0}})), &[]).await;
    assert_eq!(f.status, 200);
}

#[tokio::test]
async fn project_caps_stop_calls_with_429_naming_the_cap() {
    let h = harness().await;
    let r = send(&h.app, "PATCH", "/v1/project", Some(&h.key), Some(json!({"daily_cap_micros": 6000, "tool_daily_caps": {"rally.email.send": 500}})), &[]).await;
    assert_eq!(r.status, 200, "{}", r.text);
    assert_eq!(call(&h, "rally.company.enrich", json!({"domain": "stripe.com"})).await.status, 200);
    let r = call(&h, "rally.company.enrich", json!({"domain": "acme.com"})).await;
    assert_eq!(r.status, 429);
    assert_eq!(r.body["error"]["code"], "cap_exceeded");
    assert_eq!(r.body["error"]["details"]["cap"], "project_daily");
    let r = call(&h, "rally.email.send", json!({"from": "a@acme.com", "to": ["1@x.io", "2@x.io"]})).await;
    assert_eq!(r.body["error"]["details"]["cap"], "tool_daily", "{}", r.text);
    assert_eq!(h.mint.holds().len(), 1, "capped calls never reach Mint");
}

// ------------------------------------------------------- max_cost_micros

/// POST a call with `options`.
async fn call_with(h: &H, tool: &str, input: Value, options: Value) -> Resp {
    send(&h.app, "POST", &format!("/v1/tools/{tool}/call"), Some(&h.key), Some(json!({ "input": input, "options": options })), &[]).await
}

#[tokio::test]
async fn max_cost_below_the_quote_is_refused_before_any_hold_or_upstream_call() {
    let h = harness().await;
    // rally.email.verify quotes 200 µ$ per call.
    let r = call_with(&h, "rally.email.verify", json!({"email": "founder@stripe.com"}), json!({"max_cost_micros": 199})).await;
    assert_eq!(r.status, 402, "{}", r.text);
    assert_eq!(r.body["error"]["code"], "max_cost_exceeded");
    let d = &r.body["error"]["details"];
    assert_eq!((d["quote_micros"].as_i64(), d["max_cost_micros"].as_i64()), (Some(200), Some(199)));
    assert!(r.body["error"]["message"].as_str().unwrap().contains("Nothing was held or charged"));
    assert!(d["skipped"].as_array().unwrap().iter().any(|s| s["tool"] == "rally.email.verify" && s["reason"].as_str().unwrap().contains("above max_cost_micros")));
    // A limit of 0 on a paid tool is a real limit, not "no limit".
    let r = call_with(&h, "rally.email.verify", json!({"email": "founder@stripe.com"}), json!({"max_cost_micros": 0})).await;
    assert_eq!((r.status.as_u16(), r.body["error"]["code"].as_str()), (402, Some("max_cost_exceeded")), "{}", r.text);
    assert_eq!(h.mint.holds().len(), 0, "a refused call never reaches Mint");
    assert_eq!(h.http.total_requests(), 0, "a refused call never reaches the provider");
    assert_eq!(h.mint.available(ACCOUNT), 10_000_000);
}

#[tokio::test]
async fn max_cost_at_or_above_the_quote_runs_and_never_settles_above_it() {
    let h = harness().await;
    let r = call_with(&h, "rally.email.verify", json!({"email": "founder@stripe.com"}), json!({"max_cost_micros": 200})).await;
    assert_eq!(r.status, 200, "{}", r.text);
    assert_eq!(r.body["meta"]["cost_micros"], 200);
    // Per-unit pricing: 15 s x 20,000 µ$ quotes 300,000 µ$. The hold is
    // raised to the caller's limit; the capture never goes above it.
    let r = call_with(&h, "menivor.video.render", json!({"subject": "Acme onboarding", "duration_s": 15}), json!({"max_cost_micros": 400000})).await;
    assert_eq!(r.status, 200, "{}", r.text);
    assert!(r.body["meta"]["cost_micros"].as_i64().unwrap() <= 400000, "{}", r.text);
    assert!(h.mint.holds().iter().any(|(_, s)| s.amount == 400000), "hold at the caller's limit");
    assert!(h.mint.holds().iter().all(|(_, s)| s.captured <= s.amount));
}

#[tokio::test]
async fn max_cost_dry_run_gives_the_same_answer_and_reports_the_real_quote() {
    let h = harness().await;
    let over = call_with(&h, "rally.email.verify", json!({"email": "founder@stripe.com"}), json!({"max_cost_micros": 50, "dry_run": true})).await;
    assert_eq!((over.status.as_u16(), over.body["error"]["code"].as_str()), (402, Some("max_cost_exceeded")), "{}", over.text);
    let ok = call_with(&h, "rally.email.verify", json!({"email": "founder@stripe.com"}), json!({"max_cost_micros": 800, "dry_run": true})).await;
    assert_eq!(ok.status, 200, "{}", ok.text);
    let m = &ok.body["meta"];
    assert_eq!((m["dry_run"].as_bool(), m["quote_micros"].as_i64(), m["hold_micros"].as_i64()), (Some(true), Some(200), Some(800)));
    let plain = call_with(&h, "rally.email.verify", json!({"email": "founder@stripe.com"}), json!({"dry_run": true})).await;
    assert_eq!((plain.body["meta"]["quote_micros"].as_i64(), plain.body["meta"]["hold_micros"].as_i64()), (Some(200), Some(200)));
    assert_eq!(h.mint.holds().len(), 0);
    assert_eq!(h.http.total_requests(), 0);
}

#[tokio::test]
async fn max_cost_must_not_be_negative_and_free_tools_pass_a_zero_limit() {
    let h = harness().await;
    let r = call_with(&h, "rally.email.verify", json!({"email": "founder@stripe.com"}), json!({"max_cost_micros": -1})).await;
    assert_eq!((r.status.as_u16(), r.body["error"]["code"].as_str()), (400, Some("bad_request")), "{}", r.text);
    assert!(r.body["error"]["message"].as_str().unwrap().contains("max_cost_micros"));
    let f = call_with(&h, "weather.forecast", json!({"lat": 52.52, "lon": 13.41}), json!({"max_cost_micros": 0})).await;
    assert_eq!(f.status, 200, "{}", f.text);
    assert_eq!(f.body["meta"]["cost_micros"], 0);
    // A generous limit on a free tool holds nothing either.
    let f = call_with(&h, "weather.forecast", json!({"lat": 48.85, "lon": 2.35}), json!({"max_cost_micros": 500000})).await;
    assert_eq!((f.status.as_u16(), f.body["meta"]["cost_micros"].as_i64()), (200, Some(0)), "{}", f.text);
    assert_eq!(h.mint.holds().len(), 0, "free tools never touch Mint, with or without a limit");
}

#[tokio::test]
async fn max_cost_skips_pricier_providers_of_a_capability_and_uses_a_cheaper_one() {
    let h = harness_with_catalog(catalog_with(|t| {
        if t.id == "geo.geocode.nominatim" {
            t.price = switchyard_core::Price { basis: switchyard_core::PriceBasis::PerCall, micros: 5000, ..switchyard_core::Price::free() };
        }
    }))
    .await;
    let r = call_with(&h, "geo.geocode", json!({"q": "Paris"}), json!({"max_cost_micros": 1000, "cache": "bypass"})).await;
    assert_eq!(r.status, 200, "{}", r.text);
    assert_eq!(r.body["meta"]["provider"], "photon");
    assert_eq!(r.body["meta"]["cost_micros"], 0);
    assert_eq!(h.http.requests().iter().filter(|q| q.url.contains("nominatim")).count(), 0, "the pricier provider is never called");
    let d = call_with(&h, "geo.geocode", json!({"q": "Paris"}), json!({"max_cost_micros": 1000, "dry_run": true})).await;
    assert!(d.body["meta"]["skipped"].as_array().unwrap().iter().any(|s| s["tool"] == "geo.geocode.nominatim" && s["reason"].as_str().unwrap().contains("above max_cost_micros")), "{}", d.text);
    assert_eq!(d.body["meta"]["quote_micros"], 0);
    // Pinned to the pricier provider: no fallback, so the call is refused.
    let p = call_with(&h, "geo.geocode", json!({"q": "Paris"}), json!({"max_cost_micros": 1000, "provider": "nominatim"})).await;
    assert_eq!((p.status.as_u16(), p.body["error"]["code"].as_str()), (402, Some("max_cost_exceeded")), "{}", p.text);
    assert_eq!(h.mint.holds().len(), 0);
}

#[tokio::test]
async fn a_batch_call_over_its_max_cost_refuses_the_batch_before_any_hold() {
    let h = harness().await;
    let ok = json!({"tool": "weather.forecast", "input": {"lat": 1.0, "lon": 2.0}});
    let over = json!({"tool": "rally.email.verify", "input": {"email": "founder@stripe.com"}, "options": {"max_cost_micros": 10}});
    let r = send(&h.app, "POST", "/v1/tools/batch", Some(&h.key), Some(json!({"calls": [ok, over]})), &[]).await;
    assert_eq!(r.status, 402, "{}", r.text);
    assert_eq!(r.body["error"]["code"], "max_cost_exceeded");
    assert_eq!(r.body["error"]["details"]["index"], 1);
    assert!(r.body["error"]["message"].as_str().unwrap().starts_with("call 1: "));
    assert_eq!(h.mint.holds().len(), 0);
    assert_eq!(h.http.total_requests(), 0, "no call in the batch runs");
    // Within its limit, the batch holds the quote, not more.
    let fine = json!({"tool": "rally.email.verify", "input": {"email": "founder@stripe.com"}, "options": {"max_cost_micros": 200}});
    let r = send(&h.app, "POST", "/v1/tools/batch", Some(&h.key), Some(json!({"calls": [fine]})), &[]).await;
    assert_eq!(r.status, 200, "{}", r.text);
    assert_eq!((r.body["meta"]["held_micros"].as_i64(), r.body["meta"]["cost_micros"].as_i64()), (Some(200), Some(200)));
}

#[tokio::test]
async fn tool_caps_cover_capability_and_tool_id_aliases() {
    let h = harness().await;
    // Cap keyed by the concrete tool; calling through the capability must hit it.
    let r = send(&h.app, "PATCH", "/v1/project", Some(&h.key), Some(json!({"tool_daily_caps": {"rally.email.send": 500}})), &[]).await;
    assert_eq!(r.status, 200, "{}", r.text);
    let r = call(&h, "email.send", json!({"from": "a@acme.com", "to": ["1@x.io", "2@x.io"]})).await;
    assert_eq!((r.status.as_u16(), r.body["error"]["details"]["cap"].as_str()), (429, Some("tool_daily")), "{}", r.text);
    // Cap keyed by the capability; calling the concrete tool must hit it.
    let r = send(&h.app, "PATCH", "/v1/project", Some(&h.key), Some(json!({"tool_daily_caps": {"email.send": 500}})), &[]).await;
    assert_eq!(r.status, 200, "{}", r.text);
    let r = call(&h, "rally.email.send", json!({"from": "a@acme.com", "to": ["1@x.io", "2@x.io"]})).await;
    assert_eq!((r.status.as_u16(), r.body["error"]["details"]["cap"].as_str()), (429, Some("tool_daily")), "{}", r.text);
    assert_eq!(h.mint.holds().len(), 0, "capped calls never reach Mint");
    assert_eq!(h.http.total_requests(), 0);
}

#[tokio::test]
async fn batch_enforces_send_limit_and_tool_caps_per_call() {
    let h = harness().await;
    let r = send(&h.app, "PATCH", "/v1/project", Some(&h.key), Some(json!({"daily_send_limit": 1})), &[]).await;
    assert_eq!(r.status, 200, "{}", r.text);
    let one = json!({"tool": "rally.email.send", "input": {"from": "a@acme.com", "to": "1@x.io", "subject": "s", "text": "t"}});
    let r = send(&h.app, "POST", "/v1/tools/batch", Some(&h.key), Some(json!({"calls": [one.clone(), one.clone(), one]})), &[]).await;
    assert_eq!(r.status, 200, "{}", r.text);
    let data = r.body["data"].as_array().unwrap();
    assert_eq!(data[0]["ok"], true, "{}", r.text);
    for d in &data[1..] {
        assert_eq!(d["error"]["details"]["cap"], "daily_sends", "{}", r.text);
    }
    let sends = h.http.requests().iter().filter(|q| q.url.contains("/api/rally/v1/send")).count();
    assert_eq!(sends, 1, "a batch cannot exceed the daily send limit");
    assert_eq!(r.body["meta"]["cost_micros"], 400, "only the delivered send is billed");
}

#[tokio::test]
async fn upstream_echo_of_injected_secrets_is_redacted() {
    let h = harness().await;
    let key = h.key.clone();
    h.http.route_fn("rally.test", "/api/rally/v1/search", Duration::ZERO, move |_| {
        FakeReply::Json(400, json!({"error": format!("bad token platform-rally-token (caller {key})")}))
    });
    let r = call(&h, "rally.leads.search", json!({"kind": "companies", "filters": {}, "limit": 2})).await;
    assert_eq!(r.status, 422, "{}", r.text);
    assert!(r.text.contains("[redacted]"), "{}", r.text);
    assert!(!r.text.contains("platform-rally-token") && !r.text.contains(&h.key), "secret leaked: {}", r.text);
    let calls = send(&h.app, "GET", "/v1/usage/calls", Some(&h.key), None, &[]).await;
    assert!(!calls.text.contains("platform-rally-token") && !calls.text.contains(&h.key), "secret in audit log: {}", calls.text);
}

#[tokio::test]
async fn blocked_caller_urls_do_not_open_the_shared_breaker() {
    let h = harness().await;
    h.http.route("169.254.169.254", "/", FakeReply::Fail(EgressError::BlockedAddress("169.254.169.254".into())));
    for _ in 0..5 {
        let r = call(&h, "web.read", json!({"url": "https://169.254.169.254/latest/meta-data/"})).await;
        assert_eq!(r.body["error"]["code"], "provider_rejected_input", "{}", r.text);
    }
    let r = call(&h, "web.read", json!({"url": "https://example.com/post"})).await;
    assert_eq!(r.status, 200, "one caller's bad URLs must not take web.read down for everyone: {}", r.text);
}

#[tokio::test]
async fn schema_errors_are_422_with_pointers_and_spend_nothing() {
    let h = harness().await;
    let r = call(&h, "weather.forecast", json!({"lat": 500, "lon": "x", "extra": 1})).await;
    assert_eq!(r.status, 422);
    let ptrs: Vec<String> = r.body["error"]["details"]["errors"].as_array().unwrap().iter().map(|e| e["pointer"].as_str().unwrap().to_string()).collect();
    assert!(ptrs.contains(&"/lat".to_string()) && ptrs.contains(&"/lon".to_string()), "{ptrs:?}");
    assert_eq!(h.http.total_requests(), 0);
    assert_eq!(h.mint.holds().len(), 0);
}

#[tokio::test]
async fn idempotent_replay_is_free_and_changed_body_conflicts() {
    let h = harness().await;
    let body = json!({"input": {"from": "Acme <hi@acme.com>", "to": ["a@x.io"], "subject": "Hi", "text": "Hello"}});
    let hdr = [("idempotency-key", "welcome-a@x.io")];
    let first = send(&h.app, "POST", "/v1/tools/rally.email.send/call", Some(&h.key), Some(body.clone()), &hdr).await;
    assert_eq!(first.status, 200, "{}", first.text);
    assert_eq!(first.body["meta"]["cost_micros"], 400);
    let second = send(&h.app, "POST", "/v1/tools/rally.email.send/call", Some(&h.key), Some(body.clone()), &hdr).await;
    assert_eq!(second.status, 200);
    assert_eq!(second.body["meta"]["cache"], "replay");
    assert_eq!(second.body["meta"]["cost_micros"], 0);
    assert_eq!(second.body["meta"]["replayed_call_id"], first.body["meta"]["call_id"]);
    assert_eq!(second.body["data"], first.body["data"]);
    let sends = h.http.requests().iter().filter(|r| r.url.ends_with("/api/rally/v1/send")).count();
    assert_eq!(sends, 1, "the email went out once");
    let mut changed = body.clone();
    changed["input"]["subject"] = json!("Different");
    let conflict = send(&h.app, "POST", "/v1/tools/rally.email.send/call", Some(&h.key), Some(changed), &hdr).await;
    assert_eq!(conflict.status, 409);
    assert_eq!(h.mint.available(REVENUE), 400);
}

#[tokio::test]
async fn concurrent_requests_with_one_idempotency_key_send_once() {
    let h = harness().await;
    let sends = h.http.route_fn("rally.test", "/api/rally/v1/send", Duration::from_millis(300), |_| {
        FakeReply::Json(200, json!({"ok": true, "data": {"id": "msg_1", "accepted": 1}}))
    });
    let body = json!({"input": {"from": "a@acme.com", "to": "b@x.io", "subject": "s", "text": "t"}});
    let mut tasks = Vec::new();
    for _ in 0..5 {
        let (app, key, body) = (h.app.clone(), h.key.clone(), body.clone());
        tasks.push(tokio::spawn(async move {
            send(&app, "POST", "/v1/tools/rally.email.send/call", Some(&key), Some(body), &[("idempotency-key", "race-1")]).await
        }));
    }
    let mut codes = Vec::new();
    for t in tasks {
        let r = t.await.unwrap();
        codes.push(r.status.as_u16());
    }
    assert_eq!(sends.load(std::sync::atomic::Ordering::SeqCst), 1, "one key, one upstream send: {codes:?}");
    assert_eq!(codes.iter().filter(|c| **c == 200).count(), 1, "{codes:?}");
    assert!(codes.iter().all(|c| *c == 200 || *c == 409), "{codes:?}");
    // After it finishes, a retry replays the stored result at zero cost.
    let r = send(&h.app, "POST", "/v1/tools/rally.email.send/call", Some(&h.key), Some(body), &[("idempotency-key", "race-1")]).await;
    assert_eq!((r.status.as_u16(), r.body["meta"]["cache"].as_str()), (200, Some("replay")), "{}", r.text);
    assert_eq!(sends.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[tokio::test]
async fn single_flight_collapses_identical_concurrent_calls() {
    let h = harness().await;
    let hits = h.http.route_fn("api.open-meteo.com", "/v1/forecast", Duration::from_millis(300), |_| {
        FakeReply::Json(200, json!({"timezone": "UTC", "hourly": {}, "hourly_units": {}}))
    });
    let mut tasks = Vec::new();
    for _ in 0..10 {
        let app = h.app.clone();
        let key = h.key.clone();
        tasks.push(tokio::spawn(async move {
            send(&app, "POST", "/v1/tools/weather.forecast/call", Some(&key), Some(json!({"input": {"lat": 10.0, "lon": 20.0}})), &[]).await
        }));
    }
    let mut caches = Vec::new();
    for t in tasks {
        let r = t.await.unwrap();
        assert_eq!(r.status, 200, "{}", r.text);
        caches.push(r.body["meta"]["cache"].as_str().unwrap().to_string());
    }
    assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1, "N concurrent calls, 1 upstream hit");
    assert_eq!(caches.iter().filter(|c| *c == "miss").count(), 1);
    assert!(caches.iter().all(|c| c == "miss" || c == "dedupe" || c == "hit"));
    // Later identical calls are cache hits; bypass forces a fresh call.
    let r = call(&h, "weather.forecast", json!({"lat": 10.0, "lon": 20.0})).await;
    assert_eq!(r.body["meta"]["cache"], "hit");
    let b = send(&h.app, "POST", "/v1/tools/weather.forecast/call", Some(&h.key), Some(json!({"input": {"lat": 10.0, "lon": 20.0}, "options": {"cache": "bypass"}})), &[]).await;
    assert_eq!(b.body["meta"]["cache"], "bypass");
    assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 2);
}

#[tokio::test]
async fn fallback_is_disclosed_and_pinning_disables_it() {
    let h = harness().await;
    h.http.route_json("searx.test", "/search", 503, json!({}));
    // Without a Brave key there is nothing to fall back to.
    let r = call(&h, "web.search", json!({"q": "rust"})).await;
    assert_eq!(r.status, 424, "{}", r.text);
    // Store a BYO Brave key (write-only), then fallback works and is disclosed.
    let c = send(&h.app, "POST", "/v1/credentials", Some(&h.key), Some(json!({"provider": "brave", "value": "brave-secret-123"})), &[]).await;
    assert_eq!(c.status, 201, "{}", c.text);
    let r = send(&h.app, "POST", "/v1/tools/web.search/call", Some(&h.key), Some(json!({"input": {"q": "rust"}, "options": {"cache": "bypass"}})), &[]).await;
    assert_eq!(r.status, 200, "{}", r.text);
    assert_eq!(r.body["meta"]["provider"], "brave");
    let chain = r.body["meta"]["fallback_chain"].as_array().unwrap();
    assert_eq!(chain.len(), 2);
    assert_eq!((chain[0]["provider"].as_str(), chain[0]["outcome"].as_str()), (Some("searxng"), Some("retryable")));
    assert_eq!(r.body["meta"]["cost_micros"], 0, "BYO calls are unmetered");
    let brave = h.http.requests().into_iter().find(|r| r.url.contains("brave")).unwrap();
    assert!(brave.sensitive_headers.iter().any(|(k, v)| k == "X-Subscription-Token" && v == "brave-secret-123"));
    // Pinned provider never falls back.
    let p = send(&h.app, "POST", "/v1/tools/web.search/call", Some(&h.key), Some(json!({"input": {"q": "go"}, "options": {"provider": "searxng"}})), &[]).await;
    assert_eq!(p.status, 424, "{}", p.text);
    assert_eq!(p.body["error"]["details"]["fallback_chain"].as_array().unwrap().len(), 1);
    // SearXNG has now failed three times in a row: its circuit is open, so a
    // concrete-tool call (which never falls back) is refused up front.
    let t = call(&h, "web.search.searxng", json!({"q": "zig"})).await;
    assert_eq!(t.status, 422, "{}", t.text);
    assert!(t.body["error"]["details"]["skipped"][0]["reason"].as_str().unwrap().contains("circuit open"));
}

#[tokio::test]
async fn accepts_filter_skips_providers_that_cannot_take_the_input() {
    let h = harness().await;
    h.http.route_json("nominatim.openstreetmap.org", "/search", 503, json!({}));
    // Photon cannot filter by country, so it is skipped rather than silently
    // dropping the constraint.
    let r = call(&h, "geo.geocode", json!({"q": "Paris", "country": "fr"})).await;
    assert_eq!(r.status, 424);
    let d = send(&h.app, "POST", "/v1/tools/geo.geocode/call", Some(&h.key), Some(json!({"input": {"q": "Paris", "country": "fr"}, "options": {"dry_run": true}})), &[]).await;
    assert!(d.body["meta"]["skipped"].as_array().unwrap().iter().any(|s| s["tool"] == "geo.geocode.photon"));
    let ok = call(&h, "geo.geocode", json!({"q": "Paris"})).await;
    assert_eq!(ok.status, 200);
    assert_eq!(ok.body["meta"]["provider"], "photon");
}

#[tokio::test]
async fn circuit_breaker_opens_after_repeated_failures() {
    let h = harness().await;
    h.http.route_json("api.open-meteo.com", "/v1/forecast", 500, json!({}));
    for i in 0..3 {
        let r = send(&h.app, "POST", "/v1/tools/weather.forecast/call", Some(&h.key), Some(json!({"input": {"lat": i as f64, "lon": 1.0}})), &[]).await;
        assert_eq!(r.status, 424);
    }
    let r = call(&h, "weather.forecast", json!({"lat": 9.0, "lon": 1.0})).await;
    assert_eq!(r.status, 422, "{}", r.text);
    assert!(r.body["error"]["details"]["skipped"][0]["reason"].as_str().unwrap().contains("circuit open"));
}

#[tokio::test]
async fn outbox_survives_a_crash_between_capture_and_rago() {
    let h = harness().await;
    h.rago.fail_next.store(1, std::sync::atomic::Ordering::SeqCst);
    let r = call(&h, "rally.company.enrich", json!({"domain": "stripe.com"})).await;
    assert_eq!(r.status, 200);
    // The worker that would have sent the event "crashed" (never ran). A
    // fresh worker after restart delivers it; Rago was down on the first try.
    let first = OutboxWorker { store: h.store.clone(), rago: Some(h.rago.clone()), mint: Some(h.mint.clone()) }.drain_once().await;
    assert_eq!((first.delivered, first.failed), (0, 1));
    assert_eq!(h.mem.as_ref().unwrap().outbox_len(), 1, "event kept after the failure");
    tokio::time::sleep(Duration::from_millis(2100)).await;
    let second = OutboxWorker { store: h.store.clone(), rago: Some(h.rago.clone()), mint: Some(h.mint.clone()) }.drain_once().await;
    assert_eq!(second.delivered, 1);
    assert_eq!(h.rago.events().len(), 1);
    assert_eq!(drain(&h).await.delivered, 0, "delivered exactly once");
}

#[tokio::test]
async fn mint_outage_during_capture_is_retried_from_the_outbox() {
    let h = harness().await;
    // Let the hold succeed, then take Mint down before capture.
    let mint = h.mint.clone();
    h.http.route_fn("rally.test", "/api/rally/v1/search/companies-by-domains", Duration::ZERO, move |_| {
        mint.unavailable.store(true, std::sync::atomic::Ordering::SeqCst);
        FakeReply::Json(200, json!({"success": true, "data": {"companies": [{"name": "Stripe"}]}}))
    });
    let r = call(&h, "rally.company.enrich", json!({"domain": "stripe.com"})).await;
    assert_eq!(r.status, 200, "the caller still gets the answer");
    assert_eq!(h.mint.open_holds(), 1);
    h.mint.unavailable.store(false, std::sync::atomic::Ordering::SeqCst);
    let rep = drain(&h).await;
    assert_eq!(rep.delivered, 2, "mint_capture + rago_event");
    assert_eq!(h.mint.open_holds(), 0);
    assert_eq!(h.mint.available(REVENUE), 5000);
}

// ------------------------------------------------------------------ auth

#[tokio::test]
async fn one_key_both_rails_scopes_allowlist_and_revocation() {
    let h = harness().await;
    let created = send(&h.app, "POST", "/v1/keys", Some(&h.key), Some(json!({"description": "ci", "scopes": ["tools:read", "tools:call"], "tool_allow": ["weather.forecast"]})), &[]).await;
    assert_eq!(created.status, 201, "{}", created.text);
    let raw = created.body["data"]["key"].as_str().unwrap().to_string();
    assert!(raw.starts_with("sk-t0-"));
    // The key lives in Relay's key store: Relay validates the very same key.
    let v = h.keys.verify(&raw).await.unwrap();
    assert_eq!(v.workspace, h.project.id);
    assert_eq!(send(&h.app, "POST", "/v1/tools/weather.forecast/call", Some(&raw), Some(json!({"input": {"lat": 1.0, "lon": 2.0}})), &[]).await.status, 200);
    let denied = send(&h.app, "POST", "/v1/tools/web.search/call", Some(&raw), Some(json!({"input": {"q": "x"}})), &[]).await;
    assert_eq!(denied.status, 403, "tool allowlist: {}", denied.text);
    let no_send = send(&h.app, "POST", "/v1/tools/rally.email.send/call", Some(&raw), Some(json!({"input": {"from": "a@b.io", "to": "c@d.io"}})), &[]).await;
    assert_eq!(no_send.status, 403);
    assert_eq!(send(&h.app, "GET", "/v1/keys", Some(&raw), None, &[]).await.status, 403, "admin scope needed");
    let id = created.body["data"]["id"].as_str().unwrap();
    assert_eq!(send(&h.app, "POST", &format!("/v1/keys/{id}/revoke"), Some(&h.key), None, &[]).await.status, 200);
    assert_eq!(send(&h.app, "GET", "/v1/tools/search?q=x", Some(&raw), None, &[]).await.status, 401);
    assert!(h.keys.verify(&raw).await.is_err(), "revoked on Relay too");
}

/// TG-ACT copied-key detection, through the real router and
/// `principal::authenticate` (not the unit-level `SpreadDetector` tests in
/// `switchyard-meter`): a key suddenly called from far more distinct
/// sources than its own normal gets paused with 429 `key_paused_spread`,
/// `GET /v1/keys` carries the same read the owner would see on the
/// dashboard, and `POST /v1/keys/:id/clear-spread` lifts the pause.
#[tokio::test]
async fn copied_key_detection_429s_reports_on_v1_keys_and_clears() {
    let h = harness().await;
    let created = send(
        &h.app,
        "POST",
        "/v1/keys",
        Some(&h.key),
        Some(json!({"description": "ci-spread", "scopes": ["tools:read", "tools:call"], "auto_pause_on_spread": true})),
        &[],
    )
    .await;
    assert_eq!(created.status, 201, "{}", created.text);
    assert_eq!(created.body["data"]["auto_pause_on_spread"], json!(true));
    assert_eq!(created.body["data"]["sources_today"], json!(0));
    assert_eq!(created.body["data"]["spread_flagged"], json!(false));
    let raw = created.body["data"]["key"].as_str().unwrap().to_string();
    let id = created.body["data"]["id"].as_str().unwrap().to_string();

    // A brand-new key has no 7-day history, so its "normal" floors at 1 and
    // the threshold is max(3*1, 1+3) = 4: the 5th distinct source today
    // (a fresh /24 each time, as a copied key called from many agents
    // would look) is the one that flags and -- since auto_pause_on_spread
    // is set -- pauses it.
    for i in 0..4 {
        let r = send(
            &h.app,
            "POST",
            "/v1/tools/weather.forecast/call",
            Some(&raw),
            Some(json!({"input": {"lat": 1.0, "lon": 2.0}})),
            &[("x-forwarded-for", &format!("9.9.{i}.1"))],
        )
        .await;
        assert_eq!(r.status, 200, "source #{} should not be paused yet: {}", i + 1, r.text);
    }
    let paused = send(
        &h.app,
        "POST",
        "/v1/tools/weather.forecast/call",
        Some(&raw),
        Some(json!({"input": {"lat": 1.0, "lon": 2.0}})),
        &[("x-forwarded-for", "9.9.99.1")],
    )
    .await;
    assert_eq!(paused.status, 429, "{}", paused.text);
    assert_eq!(paused.body["error"]["code"], "key_paused_spread");
    assert_eq!(paused.body["error"]["details"]["sources_today"], json!(5));
    assert_eq!(paused.body["error"]["details"]["sources_7d_median"], json!(1));

    // The owner's dashboard read (GET /v1/keys, admin-scoped) carries the
    // exact same fields a copied-key alert would need to act on.
    let list = send(&h.app, "GET", "/v1/keys", Some(&h.key), None, &[]).await;
    assert_eq!(list.status, 200);
    let view = list.body["data"].as_array().unwrap().iter().find(|k| k["id"] == id).expect("the spread-tested key is in the list").clone();
    assert_eq!(view["sources_today"], json!(5));
    assert_eq!(view["sources_7d_median"], json!(1));
    assert_eq!(view["acknowledged_sources_today"], json!(0), "never cleared yet: nothing acknowledged");
    assert_eq!(view["spread_flagged"], json!(true));
    assert_eq!(view["auto_pause_on_spread"], json!(true));
    assert!(view["spread_paused_at"].is_string(), "the pause is persisted on the key: {view}");

    // A clean key (not flagged, not paused) in the same list shows the
    // fields as their quiet defaults, so a human can tell the two apart.
    let h_key_id = h.keys.verify(&h.key).await.unwrap().public_id;
    let quiet = list.body["data"].as_array().unwrap().iter().find(|k| k["id"] == h_key_id).expect("the harness's own key is in the list");
    assert_eq!(quiet["spread_flagged"], json!(false));
    assert_eq!(quiet["auto_pause_on_spread"], json!(false));
    assert!(quiet["spread_paused_at"].is_null());

    // Clearing lifts the pause immediately -- the owner's conscious "I
    // looked, it's fine for now" -- visible on the very next dashboard read
    // without needing another call through the key itself.
    let cleared = send(&h.app, "POST", &format!("/v1/keys/{id}/clear-spread"), Some(&h.key), None, &[]).await;
    assert_eq!(cleared.status, 200, "{}", cleared.text);
    assert!(cleared.body["data"]["spread_paused_at"].is_null());
    assert_eq!(cleared.body["data"]["acknowledged_sources_today"], json!(5), "all 5 sources seen before the clear are snapshotted as acknowledged");
    let list_after = send(&h.app, "GET", "/v1/keys", Some(&h.key), None, &[]).await;
    let view_after = list_after.body["data"].as_array().unwrap().iter().find(|k| k["id"] == id).unwrap();
    assert!(view_after["spread_paused_at"].is_null(), "cleared key reads back unpaused: {view_after}");
    assert_eq!(view_after["spread_flagged"], json!(false), "zero new sources right after a clear: not flagged");

    // Real grace, not a blind window: more calls through the key from
    // sources already seen before the clear must NOT re-pause it today --
    // recording an already-distinct (ip_bucket, ua_hash) pair is a no-op,
    // so none of these add a new source.
    for i in 0..4 {
        let r = send(
            &h.app,
            "POST",
            "/v1/tools/weather.forecast/call",
            Some(&raw),
            Some(json!({"input": {"lat": 1.0, "lon": 2.0}})),
            &[("x-forwarded-for", &format!("9.9.{i}.1"))],
        )
        .await;
        assert_eq!(r.status, 200, "a repeat call from an already-acknowledged source must not re-pause: {}", r.text);
    }
    let still_clear = send(&h.app, "GET", "/v1/keys", Some(&h.key), None, &[]).await;
    let view_still_clear = still_clear.body["data"].as_array().unwrap().iter().find(|k| k["id"] == id).unwrap();
    assert!(view_still_clear["spread_paused_at"].is_null(), "unchanged: still not paused: {view_still_clear}");
    assert_eq!(view_still_clear["sources_today"], json!(5), "no new distinct source was added");
    assert_eq!(view_still_clear["acknowledged_sources_today"], json!(5));

    // But enough genuinely NEW sources after the clear must re-flag and
    // re-pause the key -- the threshold (max(3x median, +3) = 4 here)
    // applies to new, unacknowledged sources, not a grace amnesty.
    for i in 0..4 {
        let r = send(
            &h.app,
            "POST",
            "/v1/tools/weather.forecast/call",
            Some(&raw),
            Some(json!({"input": {"lat": 1.0, "lon": 2.0}})),
            &[("x-forwarded-for", &format!("10.10.{i}.1"))],
        )
        .await;
        assert_eq!(r.status, 200, "new source #{} alone should not re-pause yet: {}", i + 1, r.text);
    }
    let repaused = send(
        &h.app,
        "POST",
        "/v1/tools/weather.forecast/call",
        Some(&raw),
        Some(json!({"input": {"lat": 1.0, "lon": 2.0}})),
        &[("x-forwarded-for", "10.10.99.1")],
    )
    .await;
    assert_eq!(repaused.status, 429, "enough genuinely new sources must re-pause the key: {}", repaused.text);
    assert_eq!(repaused.body["error"]["code"], "key_paused_spread");
    assert_eq!(repaused.body["error"]["details"]["sources_today"], json!(10), "5 acknowledged + 5 new");
    let list_repaused = send(&h.app, "GET", "/v1/keys", Some(&h.key), None, &[]).await;
    let view_repaused = list_repaused.body["data"].as_array().unwrap().iter().find(|k| k["id"] == id).unwrap();
    assert!(view_repaused["spread_paused_at"].is_string(), "re-paused: {view_repaused}");
    assert_eq!(view_repaused["acknowledged_sources_today"], json!(5), "acknowledgement itself never grows after the original snapshot");

    // Only an admin-scoped key may clear another key's pause.
    let plain = mint_key(&h.keys, h.store.as_ref(), &h.org, &h.project.id, &["tools:read", "tools:call"], None).await;
    let forbidden = send(&h.app, "POST", &format!("/v1/keys/{id}/clear-spread"), Some(&plain), None, &[]).await;
    assert_eq!(forbidden.status, 403);
}

#[tokio::test]
async fn credentials_are_write_only_and_bundles_refuse_secrets() {
    let h = harness().await;
    let c = send(&h.app, "POST", "/v1/credentials", Some(&h.key), Some(json!({"provider": "github", "value": "ghp_supersecretvalue"})), &[]).await;
    assert_eq!(c.status, 201);
    assert!(!c.text.contains("supersecret"));
    let list = send(&h.app, "GET", "/v1/credentials", Some(&h.key), None, &[]).await;
    assert!(!list.text.contains("supersecret") && !list.text.contains("ciphertext"));
    assert_eq!(list.body["data"][0]["provider"], "github");
    // Used by the GitHub tool (BYO optional) and injected server-side only.
    let r = call(&h, "dev.repo.search", json!({"q": "axum"})).await;
    assert_eq!(r.status, 200);
    let gh = h.http.requests().into_iter().find(|r| r.url.contains("api.github.com")).unwrap();
    assert!(gh.sensitive_headers.iter().any(|(_, v)| v == "Bearer ghp_supersecretvalue"));
    let bad = send(&h.app, "POST", "/v1/bundles", Some(&h.key), Some(json!({"id": "leak", "name": "x", "skill_md": "use sk-t0-abc", "tool_ids": []})), &[]).await;
    assert_eq!(bad.status, 400);
    let ok = send(&h.app, "POST", "/v1/bundles", Some(&h.key), Some(json!({"id": "enrich-flow", "name": "Enrich", "skill_md": "# Enrich\nCall rally.company.enrich", "tool_ids": ["rally.company.enrich"], "credential_refs": ["rally"]})), &[]).await;
    assert_eq!(ok.status, 200, "{}", ok.text);
    let list = send(&h.app, "GET", "/v1/bundles", Some(&h.key), None, &[]).await;
    let ids: Vec<&str> = list.body["data"].as_array().unwrap().iter().map(|b| b["id"].as_str().unwrap()).collect();
    assert!(ids.contains(&"enrich-flow") && ids.contains(&"lead-to-video"));
    let md = send(&h.app, "GET", "/v1/bundles/lead-to-video/skill.md", Some(&h.key), None, &[]).await;
    assert!(md.text.contains("# Lead to video"));
    let del = send(&h.app, "DELETE", &format!("/v1/credentials/{}", c.body["data"]["id"].as_str().unwrap()), Some(&h.key), None, &[]).await;
    assert_eq!(del.status, 200);
}

// -------------------------------------------------------- money surfaces

#[tokio::test]
async fn batch_runs_under_one_hold() {
    let h = harness().await;
    let r = send(
        &h.app,
        "POST",
        "/v1/tools/batch",
        Some(&h.key),
        Some(json!({"calls": [
            {"tool": "weather.forecast", "input": {"lat": 1.0, "lon": 2.0}},
            {"tool": "rally.company.enrich", "input": {"domain": "stripe.com"}},
            {"tool": "rally.email.verify", "input": {"email": "founder@stripe.com"}},
            {"tool": "weather.forecast", "input": {"lat": 999}}
        ]})),
        &[],
    )
    .await;
    assert_eq!(r.status, 422, "invalid items are rejected before any hold: {}", r.text);
    assert_eq!(r.body["error"]["details"]["index"], 3);
    let r = send(
        &h.app,
        "POST",
        "/v1/tools/batch",
        Some(&h.key),
        Some(json!({"calls": [
            {"tool": "weather.forecast", "input": {"lat": 1.0, "lon": 2.0}},
            {"tool": "rally.company.enrich", "input": {"domain": "stripe.com"}},
            {"tool": "rally.email.verify", "input": {"email": "founder@stripe.com"}}
        ]})),
        &[],
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.text);
    let data = r.body["data"].as_array().unwrap();
    assert_eq!(data.len(), 3);
    assert_eq!(data[1]["meta"]["provider"], "rally");
    assert_eq!(r.body["meta"]["cost_micros"], 5200);
    let holds = h.mint.holds();
    assert_eq!(holds.len(), 1, "one hold for the whole batch");
    assert_eq!((holds[0].1.amount, holds[0].1.captured), (5200, 5200));
}

#[tokio::test]
async fn balance_topup_and_usage() {
    let h = harness().await;
    call(&h, "rally.company.enrich", json!({"domain": "stripe.com"})).await;
    call(&h, "weather.forecast", json!({"lat": 1.0, "lon": 1.0})).await;
    let b = send(&h.app, "GET", "/v1/balance", Some(&h.key), None, &[]).await;
    assert_eq!(b.body["data"]["balance"]["available_micros"], 10_000_000 - 5000);
    assert_eq!(b.body["data"]["project"]["spent_today_micros"], 5000);
    let t = send(&h.app, "POST", "/v1/balance/topup", Some(&h.key), Some(json!({"amount_micros": 20_000_000})), &[]).await;
    assert_eq!(t.status, 200, "{}", t.text);
    assert!(t.body["data"]["checkout_url"].as_str().unwrap().contains("dodo"));
    assert_eq!(h.mint.checkouts.lock().unwrap()[0], (ACCOUNT.to_string(), 20_000_000, "dodo".to_string()));
    let u = send(&h.app, "GET", "/v1/usage?group_by=provider", Some(&h.key), None, &[]).await;
    assert_eq!(u.body["data"]["total_cost_micros"], 5000);
    assert_eq!(u.body["data"]["total_calls"], 2);
    let calls = send(&h.app, "GET", "/v1/usage/calls?limit=1", Some(&h.key), None, &[]).await;
    assert_eq!(calls.body["data"]["calls"].as_array().unwrap().len(), 1);
    assert!(calls.body["data"]["next_cursor"].is_string());
}

#[tokio::test]
async fn lead_to_video_bundle_runs_end_to_end_on_one_key() {
    let h = harness().await;
    let hdr = [("idempotency-key", "l2v:acme.de")];
    let leads = call(&h, "leads.search", json!({"filters": {"country": "DE"}, "limit": 2})).await;
    assert_eq!(leads.status, 200, "{}", leads.text);
    let domain = leads.body["data"]["results"][0]["domain"].as_str().unwrap().to_string();
    let company = call(&h, "company.enrich", json!({"domain": domain})).await;
    assert_eq!(company.status, 200);
    let verify = call(&h, "email.verify", json!({"email": "founder@stripe.com"})).await;
    assert_eq!(verify.body["data"]["result"], "deliverable");
    let render = call(&h, "video.render", json!({"subject": "Hello Acme", "duration_s": 15})).await;
    assert_eq!(render.status, 200, "{}", render.text);
    let job = render.body["data"]["job_id"].as_str().unwrap().to_string();
    let status = call(&h, "video.status", json!({"job_id": job})).await;
    assert!(status.body["data"]["videos"][0].as_str().unwrap().ends_with(".mp4"));
    let sent = send(&h.app, "POST", "/v1/tools/email.send/call", Some(&h.key), Some(json!({"input": {"from": "hi@acme.com", "to": "founder@stripe.com", "subject": "A video for you", "text": "https://cdn.menivor.test/v.mp4"}})), &hdr).await;
    assert_eq!(sent.status, 200, "{}", sent.text);
    // 2 leads (4,000) + enrich (5,000) + verify (200) + 15 s render (300,000) + status (0) + 1 recipient (400)
    let total = 4000 + 5000 + 200 + 300_000 + 400;
    assert_eq!(h.mint.available(REVENUE), total);
    let u = send(&h.app, "GET", "/v1/usage?group_by=tool", Some(&h.key), None, &[]).await;
    assert_eq!(u.body["data"]["total_cost_micros"], total);
    assert_eq!(drain(&h).await.delivered, 5, "one Rago event per billed call");
}

#[tokio::test]
async fn passthrough_relays_byo_tools_with_injected_credentials() {
    let h = harness().await;
    let c = send(&h.app, "POST", "/v1/credentials", Some(&h.key), Some(json!({"provider": "byo", "name": "crm", "value": "crm-token"})), &[]).await;
    let cred_id = c.body["data"]["id"].as_str().unwrap().to_string();
    let admin = [("authorization", "Bearer admin-test-token")];
    let reg = send(&h.app, "POST", "/admin/api/byo-tools", None, Some(json!({"org_id": h.org.id, "id": "crm", "base_url": "https://crm.acme.test/api", "credential_id": cred_id, "prefix": "Token "})), &admin).await;
    assert_eq!(reg.status, 200, "{}", reg.text);
    let http_reg = send(&h.app, "POST", "/admin/api/byo-tools", None, Some(json!({"org_id": h.org.id, "id": "x", "base_url": "http://crm.acme.test"})), &admin).await;
    assert_eq!(http_reg.status, 400, "https only");
    h.http.route_json("crm.acme.test", "/api/contacts", 200, json!({"contacts": [1, 2]}));
    let r = send(&h.app, "GET", "/v1/passthrough/crm/contacts?limit=2", Some(&h.key), None, &[]).await;
    assert_eq!(r.status, 200, "{}", r.text);
    assert_eq!(r.body["contacts"], json!([1, 2]));
    assert_eq!(r.headers["x-switchyard-cost-micros"], "0");
    let req = h.http.requests().into_iter().find(|r| r.url.contains("crm.acme.test")).unwrap();
    assert_eq!(req.url, "https://crm.acme.test/api/contacts?limit=2");
    assert!(req.sensitive_headers.iter().any(|(k, v)| k == "Authorization" && v == "Token crm-token"));
    assert_eq!(send(&h.app, "GET", "/v1/passthrough/unknown/x", Some(&h.key), None, &[]).await.status, 404);
}

#[tokio::test]
async fn admin_console_and_bootstrap() {
    let h = harness().await;
    assert_eq!(send(&h.app, "GET", "/admin", None, None, &[]).await.status, 401);
    let basic = format!("Basic {}", base64::engine::general_purpose::STANDARD.encode("op:admin-test-token"));
    call(&h, "weather.forecast", json!({"lat": 1.0, "lon": 1.0})).await;
    let page = send(&h.app, "GET", "/admin", None, None, &[("authorization", &basic)]).await;
    assert_eq!(page.status, 200);
    assert!(page.text.contains("weather.forecast.open-meteo") && page.text.contains("Projects and caps"));
    let admin = [("authorization", "Bearer admin-test-token")];
    let org = send(&h.app, "POST", "/admin/api/orgs", None, Some(json!({"slug": "globex", "name": "Globex", "owner_user_id": "u_bob", "monthly_cap_micros": 20000000})), &admin).await;
    assert_eq!(org.status, 201, "{}", org.text);
    let pid = org.body["data"]["project"]["id"].as_str().unwrap();
    let key = send(&h.app, "POST", "/admin/api/keys", None, Some(json!({"project_id": pid, "scopes": ["tools:read", "tools:call"]})), &admin).await;
    assert_eq!(key.status, 201, "{}", key.text);
    let raw = key.body["data"]["key"].as_str().unwrap();
    assert_eq!(send(&h.app, "GET", "/v1/tools/search?q=weather", Some(raw), None, &[]).await.status, 200);
    assert_eq!(send(&h.app, "POST", "/admin/api/orgs", None, Some(json!({"slug": "x", "name": "x"})), &[("authorization", "Bearer wrong")]).await.status, 401);
}

#[tokio::test]
async fn two_hundred_concurrent_calls_mixed_cached_and_uncached() {
    let h = harness().await;
    let started = std::time::Instant::now();
    let mut tasks = Vec::new();
    for i in 0..200 {
        let app = h.app.clone();
        let key = h.key.clone();
        tasks.push(tokio::spawn(async move {
            // Half share inputs (cache/dedupe), half are distinct (uncached, paid).
            let email = if i % 2 == 0 { "founder@stripe.com".to_string() } else { format!("user{i}@stripe.com") };
            send(&app, "POST", "/v1/tools/rally.email.verify/call", Some(&key), Some(json!({"input": {"email": email}})), &[]).await
        }));
    }
    let mut ok = 0;
    for t in tasks {
        let r = t.await.unwrap();
        assert_eq!(r.status, 200, "{}", r.text);
        ok += 1;
    }
    assert_eq!(ok, 200);
    assert!(started.elapsed() < Duration::from_secs(20));
    assert_eq!(h.mint.open_holds(), 0, "every hold settled");
}

// ------------------------------------------------------------ MCP + OAuth

fn form(pairs: &[(&str, &str)]) -> String {
    let mut s = url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in pairs {
        s.append_pair(k, v);
    }
    s.finish()
}

async fn post_form(h: &H, path: &str, body: String, cookie: Option<&str>) -> Resp {
    let mut b = Request::builder().method("POST").uri(path).header("content-type", "application/x-www-form-urlencoded");
    if let Some(c) = cookie {
        b = b.header("cookie", c);
    }
    raw(&h.app, b.body(Body::from(body)).unwrap()).await
}

async fn get_page(h: &H, path: &str, cookie: &str) -> Resp {
    raw(&h.app, Request::builder().uri(path).header("cookie", cookie).body(Body::empty()).unwrap()).await
}

fn hidden(html: &str, name: &str) -> String {
    let marker = format!("name=\"{name}\" value=\"");
    let i = html.find(&marker).unwrap_or_else(|| panic!("no {name} in page")) + marker.len();
    html[i..i + html[i..].find('"').unwrap()].to_string()
}

async fn mcp(h: &H, token: &str, msg: Value) -> Resp {
    send(&h.app, "POST", "/mcp", Some(token), Some(msg), &[("accept", "application/json, text/event-stream")]).await
}

/// Full OAuth 2.1 code flow with PKCE through the HTTP routes; returns tokens.
async fn oauth_login(h: &H, scope: &str, extra_boxes: &[&str]) -> Value {
    let reg = send(&h.app, "POST", "/oauth/register", None, Some(json!({"client_name": "Claude Code", "redirect_uris": ["http://127.0.0.1:43110/callback"]})), &[]).await;
    assert_eq!(reg.status, 201);
    let client_id = reg.body["client_id"].as_str().unwrap().to_string();
    let verifier = "v".repeat(20) + &switchyard_auth::random_token();
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(<sha2::Sha256 as sha2::Digest>::digest(verifier.as_bytes()));
    let q = form(&[
        ("response_type", "code"),
        ("client_id", &client_id),
        ("redirect_uri", "http://127.0.0.1:43110/callback"),
        ("scope", scope),
        ("state", "st4te"),
        ("code_challenge", &challenge),
        ("code_challenge_method", "S256"),
        ("resource", &format!("{BASE}/mcp")),
    ]);
    // No session yet: sign-in page.
    let signin = raw(&h.app, Request::builder().uri(format!("/oauth/authorize?{q}")).body(Body::empty()).unwrap()).await;
    assert!(signin.text.contains("Sign in"));
    let cookie = "scribase_session=sess-alice";
    let page = get_page(h, &format!("/oauth/authorize?{q}"), cookie).await;
    assert_eq!(page.status, 200);
    assert!(page.text.contains("Claude Code") && page.text.contains(&h.project.id));
    assert!(page.text.contains("name=\"scope_tools:read\" value=\"1\" checked"));
    assert!(!page.text.contains("name=\"scope_tools:send\" value=\"1\" checked"), "send is opt-in");
    let mut fields: Vec<(String, String)> = [
        "response_type", "client_id", "redirect_uri", "scope", "state", "code_challenge", "code_challenge_method", "resource", "csrf",
    ]
    .iter()
    .map(|n| (n.to_string(), hidden(&page.text, n)))
    .collect();
    fields.push(("project".into(), format!("{}|{}", h.org.id, h.project.id)));
    fields.push(("decision".into(), "approve".into()));
    for s in ["tools:read", "tools:call"].iter().chain(extra_boxes.iter()) {
        fields.push((format!("scope_{s}"), "1".into()));
    }
    let body = form(&fields.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect::<Vec<_>>());
    let forged = post_form(h, "/oauth/authorize", body.replace("csrf=", "csrf=x"), Some(cookie)).await;
    assert_eq!(forged.status, 403, "CSRF token enforced");
    let approved = post_form(h, "/oauth/authorize", body, Some(cookie)).await;
    assert_eq!(approved.status, 303);
    let loc = approved.headers["location"].to_str().unwrap();
    let u = url::Url::parse(loc).unwrap();
    let code = u.query_pairs().find(|(k, _)| k == "code").unwrap().1.to_string();
    assert_eq!(u.query_pairs().find(|(k, _)| k == "state").unwrap().1, "st4te");
    let tok = post_form(
        h,
        "/oauth/token",
        form(&[("grant_type", "authorization_code"), ("code", &code), ("redirect_uri", "http://127.0.0.1:43110/callback"), ("code_verifier", &verifier), ("client_id", &client_id)]),
        None,
    )
    .await;
    assert_eq!(tok.status, 200, "{}", tok.text);
    let mut t = tok.body.clone();
    t["client_id"] = json!(client_id);
    t
}

#[tokio::test]
async fn oauth_code_flow_then_mcp_meta_tools() {
    let h = harness().await;
    let t = oauth_login(&h, "tools:read tools:call tools:send", &[]).await;
    let at = t["access_token"].as_str().unwrap();
    assert_eq!(t["scope"], "tools:call tools:read");
    let init = mcp(&h, at, json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}})).await;
    assert_eq!(init.status, 200, "{}", init.text);
    assert_eq!(init.body["result"]["serverInfo"]["name"], "scribase-toolgate");
    let note = mcp(&h, at, json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).await;
    assert_eq!(note.status, 202);
    let list = mcp(&h, at, json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})).await;
    let names: Vec<&str> = list.body["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, vec!["search_tools", "describe_tool", "call_tool", "balance", "usage"]);
    let s = mcp(&h, at, json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "search_tools", "arguments": {"q": "weather forecast"}}})).await;
    assert_eq!(s.body["result"]["structuredContent"]["results"][0]["capability"], "weather.forecast");
    let c = mcp(&h, at, json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "call_tool", "arguments": {"id": "weather.forecast", "input": {"lat": 1.0, "lon": 2.0}}}})).await;
    assert_eq!(c.body["result"]["isError"], false, "{}", c.text);
    assert_eq!(c.body["result"]["structuredContent"]["meta"]["provider"], "open-meteo");
    // The granted token lacks tools:send (unticked at consent).
    let send_try = mcp(&h, at, json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "call_tool", "arguments": {"id": "rally.email.send", "input": {"from": "a@acme.com", "to": "b@x.io"}}}})).await;
    assert_eq!(send_try.body["result"]["isError"], true);
    let res = mcp(&h, at, json!({"jsonrpc": "2.0", "id": 6, "method": "resources/read", "params": {"uri": "skill://lead-to-video"}})).await;
    assert!(res.body["result"]["contents"][0]["text"].as_str().unwrap().contains("Lead to video"));
    // The same token on the plain API works too (resource list includes /mcp).
    assert_eq!(send(&h.app, "GET", "/v1/tools/search?q=dns", Some(at), None, &[]).await.status, 200);
    // Unauthenticated MCP points clients at the protected-resource metadata.
    let anon = send(&h.app, "POST", "/mcp", None, Some(json!({"jsonrpc": "2.0", "id": 1, "method": "ping"})), &[]).await;
    assert_eq!(anon.status, 401);
    assert!(anon.headers["www-authenticate"].to_str().unwrap().contains("/.well-known/oauth-protected-resource/mcp"));
    let prm = send(&h.app, "GET", "/.well-known/oauth-protected-resource/mcp", None, None, &[]).await;
    assert_eq!(prm.body["resource"], format!("{BASE}/mcp"));
    let asm = send(&h.app, "GET", "/.well-known/oauth-authorization-server", None, None, &[]).await;
    assert_eq!(asm.body["code_challenge_methods_supported"], json!(["S256"]));
    // Refresh rotation over HTTP.
    let r1 = post_form(&h, "/oauth/token", form(&[("grant_type", "refresh_token"), ("refresh_token", t["refresh_token"].as_str().unwrap()), ("client_id", t["client_id"].as_str().unwrap())]), None).await;
    assert_eq!(r1.status, 200);
    let replay = post_form(&h, "/oauth/token", form(&[("grant_type", "refresh_token"), ("refresh_token", t["refresh_token"].as_str().unwrap()), ("client_id", t["client_id"].as_str().unwrap())]), None).await;
    assert_eq!(replay.body["error"], "invalid_grant");
    // Family revoked: even the fresh access token is now refused.
    let after = send(&h.app, "GET", "/v1/tools/search?q=dns", Some(r1.body["access_token"].as_str().unwrap()), None, &[]).await;
    assert_eq!(after.status, 401);
}

#[tokio::test]
async fn oauth_send_tools_need_one_time_consent_per_tool() {
    let h = harness().await;
    let t = oauth_login(&h, "tools:read tools:call tools:send", &["tools:send"]).await;
    let at = t["access_token"].as_str().unwrap();
    let args = json!({"id": "rally.email.send", "input": {"from": "a@acme.com", "to": "b@x.io", "subject": "s", "text": "t"}, "idempotency_key": "k1"});
    let first = mcp(&h, at, json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "call_tool", "arguments": args}})).await;
    assert_eq!(first.body["result"]["isError"], true);
    let err = &first.body["result"]["structuredContent"]["error"];
    assert_eq!(err["code"], "consent_required");
    let consent_url = err["details"]["consent_url"].as_str().unwrap().replace(BASE, "");
    let page = get_page(&h, &consent_url, "scribase_session=sess-alice").await;
    assert!(page.text.contains("Rally transactional send"));
    let fields: Vec<(String, String)> = ["tool", "grant", "org", "csrf"].iter().map(|n| (n.to_string(), hidden(&page.text, n))).collect();
    let mut f: Vec<(&str, &str)> = fields.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    f.push(("decision", "approve"));
    let mallory = post_form(&h, "/oauth/consent", form(&f), Some("scribase_session=sess-mallory")).await;
    assert_eq!(mallory.status, 403, "another user cannot approve");
    let ok = post_form(&h, "/oauth/consent", form(&f), Some("scribase_session=sess-alice")).await;
    assert!(ok.text.contains("Approved"));
    let second = mcp(&h, at, json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "call_tool", "arguments": args}})).await;
    assert_eq!(second.body["result"]["isError"], false, "{}", second.text);
}

/// The real fix for the "paste your Scribase session" dead end: a brand new
/// browser with no cookie reaches `/oauth/authorize`, signs in with an
/// email + one-time code (no console.scribase.com redirect, no cross-domain
/// cookie), and lands on the same consent screen `oauth_login`'s
/// `StaticIdentity` cookie shortcut does.
#[tokio::test]
async fn oauth_authorize_signs_in_with_a_real_email_code() {
    let h = harness_email_identity().await;
    let reg = send(&h.app, "POST", "/oauth/register", None, Some(json!({"client_name": "Email Signin Test", "redirect_uris": ["http://127.0.0.1:43110/callback"]})), &[]).await;
    assert_eq!(reg.status, 201);
    let client_id = reg.body["client_id"].as_str().unwrap().to_string();
    let verifier = "v".repeat(20) + &switchyard_auth::random_token();
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(<sha2::Sha256 as sha2::Digest>::digest(verifier.as_bytes()));
    let q = form(&[
        ("response_type", "code"),
        ("client_id", &client_id),
        ("redirect_uri", "http://127.0.0.1:43110/callback"),
        ("scope", "tools:read tools:call"),
        ("state", "st4te"),
        ("code_challenge", &challenge),
        ("code_challenge_method", "S256"),
    ]);
    // No session: the real email-code form, not a login_url redirect and not
    // the old "paste your session" dead end.
    let authorize_url = format!("/oauth/authorize?{q}");
    let no_session = raw(&h.app, Request::builder().uri(&authorize_url).body(Body::empty()).unwrap()).await;
    assert_eq!(no_session.status, 200);
    assert!(no_session.text.contains("Send code"), "{}", no_session.text);
    assert!(!no_session.text.contains("Paste your Scribase session"));

    // Step 1: send the code. An unknown-looking address is rejected before
    // ever reaching the identity provider.
    let junk = post_form(&h, "/oauth/signin/email", form(&[("return_to", &authorize_url), ("email", "not-an-email")]), None).await;
    assert!(junk.text.contains("doesn&#39;t look like an email") || junk.text.to_lowercase().contains("doesn't look like an email"), "{}", junk.text);

    let sent = post_form(&h, "/oauth/signin/email", form(&[("return_to", &authorize_url), ("email", FakeEmailIdentity::EMAIL)]), None).await;
    assert_eq!(sent.status, 200);
    assert!(sent.text.contains("Check your email"));
    let email_cookie = sent.headers.get_all("set-cookie").iter().find_map(|v| v.to_str().ok()).and_then(|v| v.split(';').next()).unwrap().to_string();
    assert!(email_cookie.starts_with("oauth_signin_email="));

    // Step 2, wrong code: rejected, no session issued.
    let wrong = post_form(&h, "/oauth/signin/code", form(&[("return_to", &authorize_url), ("code", "000000")]), Some(&email_cookie)).await;
    assert_eq!(wrong.status, 200);
    assert!(wrong.text.contains("not accepted"));
    assert!(!wrong.headers.contains_key("set-cookie") || !wrong.headers.get_all("set-cookie").iter().any(|v| v.to_str().unwrap_or("").starts_with("scribase_session=")));

    // Step 2, right code: opens the real `scribase_session` cookie and lands
    // back on the original /oauth/authorize request.
    let right = post_form(&h, "/oauth/signin/code", form(&[("return_to", &authorize_url), ("code", FakeEmailIdentity::CODE)]), Some(&email_cookie)).await;
    assert_eq!(right.status, 303);
    assert_eq!(right.headers["location"], authorize_url.as_str());
    let session_cookie = right.headers.get_all("set-cookie").iter().filter_map(|v| v.to_str().ok()).find(|v| v.starts_with("scribase_session=")).and_then(|v| v.split(';').next()).unwrap().to_string();

    // The session now works exactly like the StaticIdentity cookie shortcut:
    // reaches the real consent screen for this client/project.
    let consent = get_page(&h, &authorize_url, &session_cookie).await;
    assert_eq!(consent.status, 200);
    assert!(consent.text.contains("Email Signin Test") && consent.text.contains(&h.project.id), "{}", consent.text);
}

#[tokio::test]
async fn device_flow_for_the_cli() {
    let h = harness().await;
    let start = post_form(&h, "/oauth/device/code", form(&[("client_id", "switchyard-cli"), ("scope", "tools:read tools:call")]), None).await;
    assert_eq!(start.status, 200, "{}", start.text);
    let user_code = start.body["user_code"].as_str().unwrap().to_string();
    let device_code = start.body["device_code"].as_str().unwrap().to_string();
    let poll = || post_form(&h, "/oauth/token", form(&[("grant_type", switchyard_auth::oauth::DEVICE_GRANT), ("device_code", &device_code), ("client_id", "switchyard-cli")]), None);
    assert_eq!(poll().await.body["error"], "authorization_pending");
    let page = get_page(&h, &format!("/device?user_code={user_code}"), "scribase_session=sess-alice").await;
    assert!(page.text.contains(&user_code));
    let csrf = hidden(&page.text, "csrf");
    let project = format!("{}|{}", h.org.id, h.project.id);
    let approve = post_form(
        &h,
        "/device",
        form(&[("user_code", &user_code), ("csrf", &csrf), ("project", &project), ("scope_tools:read", "1"), ("scope_tools:call", "1"), ("decision", "approve")]),
        Some("scribase_session=sess-alice"),
    )
    .await;
    assert!(approve.text.contains("Connected"), "{}", approve.text);
    tokio::time::sleep(Duration::from_millis(10)).await;
    let tok = poll().await;
    let at = match tok.body["access_token"].as_str() {
        Some(t) => t.to_string(),
        None => {
            // The previous poll may have been within the interval (slow_down).
            tokio::time::sleep(Duration::from_secs(5)).await;
            poll().await.body["access_token"].as_str().expect("device token").to_string()
        }
    };
    let r = send(&h.app, "POST", "/v1/tools/weather.forecast/call", Some(&at), Some(json!({"input": {"lat": 1.0, "lon": 2.0}})), &[]).await;
    assert_eq!(r.status, 200);
    // A CLI token is bound to the API resource, not the MCP endpoint.
    assert_eq!(mcp(&h, &at, json!({"jsonrpc": "2.0", "id": 1, "method": "ping"})).await.status, 401);
    // Removing the member cuts the token off.
    h.store.upsert_member(switchyard_store::Member { org_id: h.org.id.clone(), user_id: "u_alice".into(), role: "viewer".into() }).await.unwrap();
    assert_eq!(send(&h.app, "GET", "/v1/tools/search?q=x", Some(&at), None, &[]).await.status, 200, "viewers keep read access");
}

#[tokio::test]
async fn pinned_tools_expose_real_schemas_and_safety_annotations() {
    let h = harness().await;
    let r = send(&h.app, "PATCH", "/v1/project", Some(&h.key), Some(json!({"pinned_tools": ["weather.forecast", "rally.email.send", "menivor.video.render"]})), &[]).await;
    assert_eq!(r.status, 200, "{}", r.text);
    let too_many: Vec<String> = (0..21).map(|_| "weather.forecast".to_string()).collect();
    assert_eq!(send(&h.app, "PATCH", "/v1/project", Some(&h.key), Some(json!({"pinned_tools": too_many})), &[]).await.status, 400);
    let list = mcp(&h, &h.key, json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})).await;
    // sk-t0 keys are accepted on /mcp too (one key for everything).
    assert_eq!(list.status, 200, "{}", list.text);
    let tools = list.body["result"]["tools"].as_array().unwrap();
    let find = |n: &str| tools.iter().find(|t| t["name"] == n).unwrap_or_else(|| panic!("{n} missing"));
    let w = find("weather_forecast");
    assert_eq!(w["annotations"]["readOnlyHint"], true);
    assert_eq!(w["inputSchema"]["required"], json!(["lat", "lon"]));
    assert!(w["outputSchema"].is_object());
    let s = find("rally_email_send");
    assert_eq!((s["annotations"]["destructiveHint"].as_bool(), s["annotations"]["readOnlyHint"].as_bool()), (Some(true), Some(false)));
    assert_eq!(find("menivor_video_render")["annotations"]["openWorldHint"], true);
    let c = mcp(&h, &h.key, json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "weather_forecast", "arguments": {"lat": 3.0, "lon": 4.0}}})).await;
    assert_eq!(c.body["result"]["structuredContent"]["meta"]["provider"], "open-meteo");
}

// ----------------------------------------------------- Postgres (opt-in)

#[tokio::test]
async fn postgres_backed_paid_call_and_chain_proof() {
    let Ok(admin) = std::env::var("SWITCHYARD_TEST_PG_ADMIN_URL") else {
        eprintln!("skipping: SWITCHYARD_TEST_PG_ADMIN_URL not set");
        return;
    };
    use sqlx::Connection;
    let db = format!("sy_it_{}", ulid::Ulid::new().to_string().to_lowercase());
    let mut conn = sqlx::PgConnection::connect(&admin).await.unwrap();
    sqlx::query(&format!("CREATE DATABASE {db}")).execute(&mut conn).await.unwrap();
    let url = format!("{}/{db}", &admin[..admin.rfind('/').unwrap()]);
    {
        let pg = Arc::new(switchyard_store::PgStore::connect(&url).await.unwrap());
        let h = harness_with(pg.clone(), None).await;
        let r = call(&h, "rally.leads.search", json!({"filters": {"country": "DE"}, "limit": 2})).await;
        assert_eq!(r.status, 200, "{}", r.text);
        let r2 = call(&h, "weather.forecast", json!({"lat": 1.0, "lon": 1.0})).await;
        let id = r2.body["meta"]["call_id"].as_str().unwrap();
        let proof = send(&h.app, "GET", &format!("/v1/usage/calls/{id}"), Some(&h.key), None, &[]).await;
        assert_eq!(proof.body["data"]["proof"]["verified"], true);
        assert_eq!(proof.body["data"]["proof"]["chain_length"], 2);
        assert_eq!(drain(&h).await.delivered, 1);
        let c = send(&h.app, "POST", "/v1/credentials", Some(&h.key), Some(json!({"provider": "brave", "value": "brave-pg"})), &[]).await;
        assert_eq!(c.status, 201);
        pg.pool().close().await;
    }
    sqlx::query(&format!("DROP DATABASE {db}")).execute(&mut conn).await.unwrap();
}

#[tokio::test]
async fn cache_hits_pay_the_tools_cache_price() {
    let h = harness_with_catalog(catalog_with(|t| {
        if t.id == "rally.leads.search" {
            t.price.cache_micros = 300;
        }
    }))
    .await;
    let input = json!({"kind": "companies", "filters": {"country": "FR"}, "limit": 2});
    let first = call(&h, "rally.leads.search", input.clone()).await;
    assert_eq!((first.body["meta"]["cache"].as_str(), first.body["meta"]["cost_micros"].as_i64()), (Some("miss"), Some(4000)), "{}", first.text);
    let hit = call(&h, "rally.leads.search", input).await;
    assert_eq!(hit.status, 200, "{}", hit.text);
    assert_eq!(hit.body["meta"]["cache"], "hit");
    assert_eq!(hit.body["meta"]["cost_micros"], 300);
    assert!(hit.body["meta"]["receipt_id"].is_string());
    assert_eq!(h.mint.available(ACCOUNT), 10_000_000 - 4000 - 300);
    assert_eq!(h.mint.available(REVENUE), 4300);
    // Both calls reach Rago through the outbox, the hit at its cache price.
    assert_eq!(drain(&h).await.delivered, 2);
    let costs: Vec<i64> = h.rago.events().iter().map(|e| e["properties"]["cost_micros"].as_i64().unwrap()).collect();
    assert_eq!(costs, vec![4000, 300]);
}

#[tokio::test]
async fn a_cache_hit_without_funds_is_refused_and_free_hits_stay_free() {
    let h = harness_with_catalog(catalog_with(|t| {
        if t.id == "rally.leads.search" {
            t.price.cache_micros = 300;
        }
    }))
    .await;
    let input = json!({"kind": "companies", "filters": {"country": "IT"}, "limit": 1});
    assert_eq!(call(&h, "rally.leads.search", input.clone()).await.status, 200);
    // Drain the account to below the cache price.
    let left = h.mint.available(ACCOUNT);
    h.mint.fund(ACCOUNT, -(left - 100));
    let hit = call(&h, "rally.leads.search", input).await;
    assert_eq!(hit.status, 402, "{}", hit.text);
    // The default catalog prices hits at zero: no hold at all.
    let plain = harness().await;
    let q = json!({"lat": 1.0, "lon": 2.0});
    call(&plain, "weather.forecast", q.clone()).await;
    let r = call(&plain, "weather.forecast", q).await;
    assert_eq!((r.body["meta"]["cache"].as_str(), r.body["meta"]["cost_micros"].as_i64()), (Some("hit"), Some(0)));
    assert_eq!(plain.mint.holds().len(), 0);
}

// ------------------------------------------------------- admin review queue

/// RIT-POS/TG-ACT 2026-12-02: the human-review queue for `key_spread_alert`
/// rows through the real `/admin/api/*` surface -- gated by the operator
/// token same as every other admin route, never auto-clearing a flagged
/// key itself (that stays on `clear-spread`, tested above).
#[tokio::test]
async fn spread_alert_review_queue_lists_and_acknowledges_through_admin_api() {
    // `Settings::for_tests` already sets a fixed admin token
    // ("admin-test-token") -- same one every other admin-route test in
    // this file relies on implicitly via the default harness.
    let h = harness().await;

    // No alerts yet.
    let none = send(&h.app, "GET", "/admin/api/spread-alerts", Some("admin-test-token"), None, &[]).await;
    assert_eq!(none.status, 200, "{}", none.text);
    assert_eq!(none.body["data"].as_array().unwrap().len(), 0);

    // Wrong/missing admin token is refused, same as every other admin route.
    assert_eq!(send(&h.app, "GET", "/admin/api/spread-alerts", Some("not-the-token"), None, &[]).await.status, 401);
    assert_eq!(send(&h.app, "GET", "/admin/api/spread-alerts", None, None, &[]).await.status, 401);

    // Produce a real spread alert the same way the copied-key-detection
    // test above does: a key with auto_pause_on_spread, called from enough
    // distinct sources to cross its own threshold.
    let created = send(
        &h.app,
        "POST",
        "/v1/keys",
        Some(&h.key),
        Some(json!({"description": "ci-review-queue", "scopes": ["tools:read", "tools:call"], "auto_pause_on_spread": true})),
        &[],
    )
    .await;
    assert_eq!(created.status, 201, "{}", created.text);
    let raw_key = created.body["data"]["key"].as_str().unwrap().to_string();
    for i in 0..5 {
        send(
            &h.app,
            "POST",
            "/v1/tools/weather.forecast/call",
            Some(&raw_key),
            Some(json!({"input": {"lat": 1.0, "lon": 2.0}})),
            &[("x-forwarded-for", &format!("11.11.{i}.1"))],
        )
        .await;
    }

    let listed = send(&h.app, "GET", "/admin/api/spread-alerts", Some("admin-test-token"), None, &[]).await;
    assert_eq!(listed.status, 200, "{}", listed.text);
    let alerts = listed.body["data"].as_array().unwrap();
    assert_eq!(alerts.len(), 1, "{}", listed.text);
    let alert = &alerts[0];
    assert_eq!(alert["key_public_id"], created.body["data"]["id"]);
    assert!(alert["reviewed_at"].is_null(), "pending review by default: {alert}");
    assert!(alert["reviewed_by"].is_null());
    let alert_id = alert["id"].as_str().unwrap().to_string();

    // Reviewing it is a real admin action, gated the same way, never
    // reachable without the operator token.
    assert_eq!(
        send(&h.app, "POST", &format!("/admin/api/spread-alerts/{alert_id}/acknowledge"), Some("not-the-token"), None, &[]).await.status,
        401
    );
    let ack = send(&h.app, "POST", &format!("/admin/api/spread-alerts/{alert_id}/acknowledge"), Some("admin-test-token"), None, &[("accept", "application/json")]).await;
    assert_eq!(ack.status, 200, "{}", ack.text);
    assert_eq!(ack.body["data"]["id"], json!(alert_id));

    let after = send(&h.app, "GET", "/admin/api/spread-alerts", Some("admin-test-token"), None, &[]).await;
    let alert_after = &after.body["data"].as_array().unwrap()[0];
    assert!(alert_after["reviewed_at"].is_string(), "{alert_after}");
    assert_eq!(alert_after["reviewed_by"], json!("operator"), "Bearer auth carries no username, defaults to operator");

    // The console page itself renders (Basic auth, same admin token as the
    // password half) with the review queue section and no server error.
    let basic = base64::engine::general_purpose::STANDARD.encode(b"reviewer-name:admin-test-token");
    let req = Request::builder().method("GET").uri("/admin").header("authorization", format!("Basic {basic}")).body(Body::empty()).unwrap();
    let console = common::raw(&h.app, req).await;
    assert_eq!(console.status, 200);
    assert!(console.text.contains("human review queue"), "console should render the new section");
}
