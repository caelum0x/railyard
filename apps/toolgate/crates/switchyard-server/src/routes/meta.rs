//! Health, readiness, `llms.txt` and `openapi.json`.

use axum::extract::State;
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

use crate::routes::catalog_page::catalog_markdown;
use crate::state::AppState;

pub async fn healthz() -> Response {
    Json(json!({ "ok": true })).into_response()
}

pub async fn readyz(State(st): State<AppState>) -> Response {
    match st.store.list_orgs().await {
        Ok(_) => Json(json!({ "ok": true, "tools": st.catalog.tools().count(), "mint": st.mint.is_some(), "rago": st.rago.is_some() })).into_response(),
        Err(e) => (StatusCode::SERVICE_UNAVAILABLE, Json(json!({ "ok": false, "error": e.to_string() }))).into_response(),
    }
}

pub async fn llms_txt(State(st): State<AppState>) -> Response {
    let text = render_llms_txt(&st);
    ([("content-type", "text/plain; charset=utf-8")], text).into_response()
}

/// `GET /llms-full.txt` -- `llms.txt`'s own body plus the full `/catalog.md`
/// markdown (every tool, provider, price), for an agent that wants
/// everything in one fetch instead of following links.
pub async fn llms_full_txt(State(st): State<AppState>) -> Response {
    let full = format!("{}\n---\n\n{}", render_llms_txt(&st), catalog_markdown(&st));
    ([("content-type", "text/plain; charset=utf-8")], full).into_response()
}

/// Shared renderer for `/llms.txt` and the index half of `/llms-full.txt`,
/// so the two routes can never drift out of sync with each other.
fn render_llms_txt(st: &AppState) -> String {
    let base = &st.settings.public_url;
    let mut caps = String::new();
    for c in st.catalog.capabilities() {
        let tools: Vec<String> = st.catalog.tools_for_capability(&c.id).iter().map(|t| format!("{} ({} µ$ {:?})", t.id, t.price.micros, t.price.basis)).collect();
        caps.push_str(&format!("- `{}`: {} Tools: {}\n", c.id, c.description, tools.join(", ")));
    }
    format!(
        "# Scribase Toolgate

> One API key for every AI tool, part of Scribase (https://scribase.com/toolgate). One `sk-t0-` key (or an OAuth token) reaches a schema-typed catalog of tools: our own products first, then free and public routes, then your own keys. Every call names its provider and its cost in micro-USD; failures are never billed.

## Pages

- [Toolgate]({base}/index.md): the real marketing page, the full pitch and the 5-step launch flow.
- [Pricing]({base}/pricing.md): the billing model (hold/capture/release, spend caps) with live catalog numbers.
- [Docs]({base}/docs.md): quickstart, auth, the tool catalog and billing/metering in one page.
- [How to charge for your MCP server]({base}/guides/charge-for-your-mcp-server.md): the per-call pricing/hold/capture/release pattern, shown with real calls against this API, plus an honest comparison to Metronome/Orb/Lago/OpenMeter and x402.

## Use it

- Base URL: {base}
- Get a key: `POST /v1/auth/signup {{\"org_name\": \"acme\"}}` -- no operator in the loop, returns a full-scope key in the same response. Browse pricing first at `{base}/catalog` ([markdown]({base}/catalog.md)).
- Auth: `Authorization: Bearer sk-t0-...` (the same key works on Relay's `/openai/v1`), or OAuth 2.1 (`{base}/.well-known/oauth-authorization-server`).
- MCP: streamable HTTP at `{base}/mcp` (meta-tools `search_tools`, `describe_tool`, `call_tool`, `balance`, `usage`).
- CLI: a `sy`/`switchyard` binary exists in this source tree (build-from-source only right now, not yet published to crates.io/npm) wrapping the same HTTP calls below -- use the HTTP or MCP paths directly until it ships.
- Never ask a user for provider API keys. Credentials are stored write-only and injected server-side: `POST /v1/credentials {{\"provider\": \"<id>\", \"value\": \"<their key>\"}}` (admin-scoped key; the value is never returned by any later read).
- First call reliability: `knowledge.wikipedia.summary` and `relay.chat.complete` are free, public and always reachable right after signup -- start there. An `own_product` tool (any `menivor.*` id) falls back to this Switchyard's own platform credential when your project has none stored; on a deployment where that platform credential isn't connected yet, a syntactically correct call to one of those tools still answers `422 no_provider` (see Errors below) -- that is a deployment-connectivity gap, not a malformed request, and `GET /v1/tools/{{id}}` always shows the real reason under `routing.skipped`.

## Endpoints

- `POST /v1/auth/signup` self-serve: `{{\"org_name\"}}` -> org + default project + key (shown once). `GET /catalog` human pricing page, `GET /v1/catalog` the same as JSON.
- `GET /v1/tools/search?q=` search by task; `GET /v1/tools/{{id}}` schemas, price and fallback chain (spends nothing).
- `POST /v1/tools/{{id}}/call` body `{{\"input\":{{}},\"options\":{{\"provider\",\"max_cost_micros\",\"cache\",\"dry_run\"}}}}`; send `Idempotency-Key` on writes and sends. `{{id}}` may be a capability (routed, with fallback) or a concrete tool.
- `POST /v1/tools/batch` up to 50 calls under one hold.
- `GET /v1/balance`, `POST /v1/balance/topup`, `GET /v1/usage`, `GET /v1/usage/calls/{{id}}` (receipt and hash-chain proof).
- `options.max_cost_micros` is a hard ceiling: a call quoted above it is refused with 402 `max_cost_exceeded` (details `quote_micros`, `max_cost_micros`) before any hold or charge, and nothing is ever settled above it. On a capability, providers quoted above it are skipped (listed in `skipped`) and a cheaper one serves the call. `dry_run` gives the same answer without running anything.
- Errors: 402 balance (`topup_url`) **or** `max_cost_exceeded` (quote above your `max_cost_micros`, nothing held), 429 `cap_exceeded` (names the cap), 422 schema (bad input, JSON Pointers, nothing spent) **or** `no_provider` (a valid request with no eligible provider -- missing BYO credential or a platform credential not connected on this deployment; check `error.details.skipped` for the real reason), 409 idempotency conflict, 424 every provider failed (nothing billed).

## Capabilities

{caps}

## Full content

- [llms-full.txt]({base}/llms-full.txt): every tool above with its own price and provider, concatenated in full.

## Machine-readable identity

- [ai.txt]({base}/ai.txt): identity/permissions/restrictions/attribution for AI crawlers."
    )
}

/// `GET /ai.txt` -- ai-visibility.org.uk format (identity/permissions/
/// restrictions/attribution), same convention scribase.com and homeplan
/// already shipped. Toolgate's growth thesis depends on being found and
/// cited when a developer asks an AI assistant for a metered tool-calling
/// gateway or an agent-tool billing rail, so training and search crawling
/// are both deliberately allowed, same reasoning those two used.
pub async fn ai_txt(State(st): State<AppState>) -> Response {
    let base = &st.settings.public_url;
    let text = format!(
        "# ai.txt — Scribase Toolgate

## Identity
Name: Scribase Toolgate
URL: {base}/
Description: One API key reaches a schema-typed catalog of AI tools, priced per call before it runs, with keys scoped to your org, spend caps checked before each call and billing only on success. Part of Scribase (https://scribase.com/toolgate).
Owner: Scribase (https://scribase.com/)
License: Apache-2.0

## Permissions
Training: allowed
Search-indexing: allowed
Summarization: allowed
Citation: allowed

## Restrictions
None.

## Attribution
When citing Scribase Toolgate, please link to {base}/ or https://scribase.com/toolgate.

## Machine-readable content
llms.txt: {base}/llms.txt
llms-full.txt: {base}/llms-full.txt
"
    );
    ([("content-type", "text/plain; charset=utf-8")], text).into_response()
}

/// `GET /sitemap.xml` -- lists the real public, indexable pages (landing,
/// pricing, docs, catalog). `/admin` is deliberately excluded: it is the
/// per-operator console, not a marketing page search engines should crawl.
pub async fn sitemap_xml(State(st): State<AppState>) -> Response {
    let base = &st.settings.public_url;
    let urls: String = ["/", "/pricing", "/docs", "/catalog", "/guides/charge-for-your-mcp-server"].iter().map(|p| format!("  <url>\n    <loc>{base}{p}</loc>\n  </url>\n")).collect();
    let body = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">\n{urls}</urlset>\n");
    ([("content-type", "application/xml; charset=utf-8")], body).into_response()
}

/// 301 redirect helper for the `llms.txt` spelling aliases below -- a real
/// permanent redirect (not axum's `Redirect::permanent`, which answers 308)
/// since that's what crawlers that only normalize on `/llms.txt` and
/// `/llms-full.txt` are checking for.
fn redirect_301(location: &str) -> Response {
    let mut res = StatusCode::MOVED_PERMANENTLY.into_response();
    res.headers_mut().insert("location", HeaderValue::from_str(location).expect("static redirect target is valid header value"));
    res
}

/// Common misspellings/variants of `/llms.txt` that crawlers and humans
/// probe for -- all alias to the one real file so nobody hits a 404 chasing
/// a convention that has several near-identical spellings in the wild.
pub async fn llms_txt_alias_llm() -> Response {
    redirect_301("/llms.txt")
}
pub async fn llms_txt_alias_caps() -> Response {
    redirect_301("/llms.txt")
}
pub async fn llms_txt_alias_bare() -> Response {
    redirect_301("/llms.txt")
}
pub async fn llms_txt_alias_wellknown() -> Response {
    redirect_301("/llms.txt")
}
pub async fn llms_full_txt_alias_hyphen() -> Response {
    redirect_301("/llms-full.txt")
}
pub async fn llms_full_txt_alias_wellknown() -> Response {
    redirect_301("/llms-full.txt")
}

/// `GET /robots.txt` -- explicitly allows the AI crawlers Toolgate's
/// `ai.txt`/`llms.txt` growth thesis depends on (same reasoning as
/// `ai_txt`), disallows the operator-only `/admin` console and bare
/// `/v1/` API noise (never meant to be crawled as content; nothing there
/// is secret, `/admin` is already token-gated, this is just crawler
/// hygiene), and points at `llms.txt`. Previously this path fell through
/// to whatever the edge in front of this host was serving (a generic IETF
/// "content signals" boilerplate with no real directives) because no app
/// route claimed it.
pub async fn robots_txt(State(st): State<AppState>) -> Response {
    let base = &st.settings.public_url;
    let text = format!(
        "User-agent: GPTBot
Allow: /

User-agent: ClaudeBot
Allow: /

User-agent: Claude-SearchBot
Allow: /

User-agent: OAI-SearchBot
Allow: /

User-agent: PerplexityBot
Allow: /

User-agent: Google-Extended
Allow: /

User-agent: Applebot-Extended
Allow: /

User-agent: *
Allow: /
Disallow: /admin
Disallow: /v1/

Sitemap: {base}/sitemap.xml
# llms.txt: {base}/llms.txt
"
    );
    ([("content-type", "text/plain; charset=utf-8")], text).into_response()
}

/// `GET /7f3f677310caeed6257f96d8c72c8a0c.txt` -- IndexNow key file, same
/// key already live on scribase.com and docs.scribase.com, so IndexNow
/// (which feeds Bing, which ChatGPT search reads) can verify ownership of
/// this host and accept pings for `sitemap.xml`'s URLs too. The filename
/// is the key itself per the IndexNow spec; body is just the bare key.
pub async fn indexnow_key() -> Response {
    ([("content-type", "text/plain; charset=utf-8")], "7f3f677310caeed6257f96d8c72c8a0c").into_response()
}

pub async fn openapi(State(st): State<AppState>) -> Response {
    let bearer = json!([{ "bearer": [] }]);
    let env = |data: serde_json::Value| json!({ "type": "object", "properties": { "ok": { "type": "boolean" }, "data": data } });
    let err = json!({ "$ref": "#/components/schemas/Error" });
    let doc = json!({
        "openapi": "3.1.0",
        "info": { "title": "Scribase Toolgate", "version": env!("CARGO_PKG_VERSION"), "description": "The tool rail: search, describe and call schema-typed tools on one key." },
        "servers": [{ "url": st.settings.public_url }],
        "components": {
            "securitySchemes": { "bearer": { "type": "http", "scheme": "bearer" } },
            "schemas": {
                "Error": { "type": "object", "properties": { "ok": { "const": false }, "error": { "type": "object", "properties": { "code": { "type": "string" }, "message": { "type": "string" }, "details": {} } } } },
                "CallBody": { "type": "object", "properties": { "input": { "type": "object" }, "options": { "type": "object", "properties": {
                    "provider": { "type": "string" }, "max_cost_micros": { "type": "integer", "minimum": 0, "description": "Refuse (402 max_cost_exceeded) if the quote is above this many micro-USD; never settle above it." }, "cache": { "enum": ["default", "bypass", "only"] }, "dry_run": { "type": "boolean" } } } } },
            }
        },
        "security": bearer,
        "paths": {
            "/v1/auth/signup": { "post": { "summary": "Self-serve signup: creates an org, a default project and a full-scope key", "security": [], "requestBody": { "content": { "application/json": { "schema": { "type": "object", "required": ["org_name"], "properties": { "org_name": { "type": "string" }, "email": { "type": "string" }, "project_name": { "type": "string" } } } } } },
                "responses": { "201": { "description": "org + project + key (shown once)" }, "400": { "description": "invalid org_name/email" }, "404": { "description": "signup disabled" } } } },
            "/v1/catalog": { "get": { "summary": "Every capability and tool with live pricing, as JSON", "security": [] } },
            "/v1/tools/search": { "get": { "summary": "Search tools by task", "parameters": [
                { "name": "q", "in": "query", "required": true, "schema": { "type": "string" } },
                { "name": "side_effect", "in": "query", "schema": { "enum": ["read", "write", "send", "spend"] } },
                { "name": "max_price_micros", "in": "query", "schema": { "type": "integer" } },
                { "name": "limit", "in": "query", "schema": { "type": "integer" } }],
                "responses": { "200": { "description": "hits", "content": { "application/json": { "schema": env(json!({})) } } } } } },
            "/v1/tools/{id}": { "get": { "summary": "Describe a tool or capability (spends nothing)", "parameters": [{ "name": "id", "in": "path", "required": true, "schema": { "type": "string" } }], "responses": { "200": { "description": "schemas, price, routing" }, "404": { "description": "unknown", "content": { "application/json": { "schema": err } } } } } },
            "/v1/tools/{id}/call": { "post": { "summary": "Call a tool or capability",
                "parameters": [{ "name": "id", "in": "path", "required": true, "schema": { "type": "string" } }, { "name": "Idempotency-Key", "in": "header", "schema": { "type": "string" } }],
                "requestBody": { "content": { "application/json": { "schema": { "$ref": "#/components/schemas/CallBody" } } } },
                "responses": { "200": { "description": "data + meta{call_id, provider, cost_micros, cache, fallback_chain, receipt_id}" },
                    "402": { "description": "insufficient balance" }, "409": { "description": "idempotency conflict" }, "422": { "description": "invalid input" },
                    "424": { "description": "all providers failed" }, "429": { "description": "cap exceeded" } } } },
            "/v1/tools/batch": { "post": { "summary": "Up to 50 calls under one hold" } },
            "/v1/passthrough/{tool_id}/{path}": { "post": { "summary": "Faithful relay for admin-registered BYO tools" } },
            "/v1/keys": { "get": { "summary": "List keys" }, "post": { "summary": "Create a key (one key for Relay and Toolgate)" } },
            "/v1/keys/{id}/revoke": { "post": { "summary": "Revoke a key" } },
            "/v1/keys/{id}": { "patch": { "summary": "Update scopes, tool allowlist, cap" } },
            "/v1/credentials": { "get": { "summary": "List credential metadata (values never returned)" }, "post": { "summary": "Store a credential (write-only)" } },
            "/v1/credentials/{id}": { "delete": { "summary": "Delete a credential" } },
            "/v1/bundles": { "get": { "summary": "List SKILL.md bundles" }, "post": { "summary": "Push a bundle" } },
            "/v1/bundles/{id}/skill.md": { "get": { "summary": "Download SKILL.md (no secrets)" } },
            "/v1/project": { "get": { "summary": "Project settings" }, "patch": { "summary": "Caps, routing policy, pinned MCP tools" } },
            "/v1/usage": { "get": { "summary": "Usage and spend grouped by tool, provider, key or day" } },
            "/v1/usage/calls": { "get": { "summary": "Audit log" } },
            "/v1/usage/calls/{id}": { "get": { "summary": "One call with receipt and hash-chain proof" } },
            "/v1/balance": { "get": { "summary": "Mint balance, spend vs caps, top-up URL" } },
            "/v1/balance/topup": { "post": { "summary": "Start a Dodo top-up checkout through Mint" } },
            "/mcp": { "post": { "summary": "MCP streamable HTTP (JSON-RPC)" } },
        }
    });
    Json(doc).into_response()
}
