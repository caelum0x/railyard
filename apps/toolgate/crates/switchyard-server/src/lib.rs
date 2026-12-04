//! # switchyard-server
//!
//! The Switchyard HTTP API (`/v1/*`), MCP endpoint (`/mcp`), OAuth 2.1
//! authorization server (`/oauth/*`, `/.well-known/*`), `/admin` console,
//! `llms.txt`/`llms-full.txt`/`ai.txt`, `/catalog.md` and `openapi.json`,
//! all on one axum router.

pub mod config;
pub mod http_util;
pub mod pipeline;
pub mod principal;
pub mod ratelimit;
pub mod routes;
pub mod routing;
pub mod state;
pub mod vaultops;

use std::collections::{BTreeMap, BTreeSet};

use axum::extract::DefaultBodyLimit;
use axum::routing::{any, delete, get, post};
use axum::Router;
use switchyard_catalog::Catalog;

pub use config::Settings;
pub use state::{AppState, Deps};

use routes::{account, admin, agentic_web, catalog_page, guide_mcp_pricing, mcp, meta, oauth, signup, site, tools};

pub fn router(st: AppState) -> Router {
    Router::new()
        .route("/healthz", get(meta::healthz))
        .route("/readyz", get(meta::readyz))
        .route("/llms.txt", get(meta::llms_txt))
        .route("/llms-full.txt", get(meta::llms_full_txt))
        .route("/ai.txt", get(meta::ai_txt))
        .route("/openapi.json", get(meta::openapi))
        .route("/sitemap.xml", get(meta::sitemap_xml))
        .route("/robots.txt", get(meta::robots_txt))
        // Same IndexNow key already live on scribase.com / docs.scribase.com.
        .route("/7f3f677310caeed6257f96d8c72c8a0c.txt", get(meta::indexnow_key))
        // Spelling/convention aliases -> 301 to the one real file.
        .route("/llm.txt", get(meta::llms_txt_alias_llm))
        .route("/LLMs.txt", get(meta::llms_txt_alias_caps))
        .route("/llms", get(meta::llms_txt_alias_bare))
        .route("/.well-known/llms.txt", get(meta::llms_txt_alias_wellknown))
        .route("/llm-full.txt", get(meta::llms_full_txt_alias_hyphen))
        .route("/.well-known/llms-full.txt", get(meta::llms_full_txt_alias_wellknown))
        // Public site: landing, pricing, docs -- Toolgate as a standalone
        // product a developer can find and try, not just the bare catalog.
        .route("/", get(site::landing_html))
        .route("/og.png", get(site::og_png))
        .route("/assets/mcp-demo.mp4", get(site::mcp_demo_mp4))
        .route("/index.md", get(site::landing_markdown))
        .route("/.md", get(site::landing_markdown))
        .route("/pricing", get(site::pricing_html))
        .route("/pricing.md", get(site::pricing_markdown))
        .route("/docs", get(site::docs_html))
        .route("/docs.md", get(site::docs_markdown))
        // Guide: a real answer page for an MCP server author who wants to
        // charge AI agents per call (per-call pricing, hold/capture/
        // release billing, scoped keys, payouts), using Toolgate's own
        // live API as the worked example.
        .route("/guides/charge-for-your-mcp-server", get(guide_mcp_pricing::html))
        .route("/guides/charge-for-your-mcp-server.md", get(guide_mcp_pricing::markdown))
        // Public signup + human catalog (items 6, 13). GET renders a real
        // landing page instead of a bare 405 -- the catalog's `Get a key`
        // CTA is a clickable <a href> straight at this path.
        .route(
            "/v1/auth/signup",
            get(signup::signup_info).post(signup::signup),
        )
        .route("/catalog", get(catalog_page::html))
        .route("/catalog.md", get(catalog_page::markdown))
        .route("/v1/catalog", get(catalog_page::as_json))
        // Open Agentic Web (Cognizant/MIT Media Lab/Mozilla/AWS MVP Profile
        // 0.3): Toolgate as a conforming agent site. Manifest and network
        // definition are CORS-enabled public artifacts; `/mcp` below gets
        // the same treatment so a peer site's runtime can call it.
        .route("/agentic-web", get(agentic_web::page))
        .route("/agentic-web/agent-manifest.json", get(agentic_web::manifest))
        .route("/agentic-web/toolgate.network.json", get(agentic_web::network))
        .route("/agentic-web/runtime.js", get(agentic_web::runtime_js))
        // Tools
        .route("/v1/tools/search", get(tools::search))
        .route("/v1/tools/batch", post(tools::batch))
        .route("/v1/tools/:id", get(tools::describe))
        .route("/v1/tools/:id/call", post(tools::call))
        .route("/v1/passthrough/:tool_id/*rest", any(tools::passthrough))
        // Account
        .route(
            "/v1/keys",
            get(account::list_keys).post(account::create_key),
        )
        .route("/v1/keys/:id", axum::routing::patch(account::patch_key))
        .route("/v1/keys/:id/revoke", post(account::revoke_key))
        .route("/v1/keys/:id/clear-spread", post(account::clear_key_spread))
        .route(
            "/v1/credentials",
            get(account::list_credentials).post(account::create_credential),
        )
        .route("/v1/credentials/:id", delete(account::delete_credential))
        .route(
            "/v1/credentials/oauth/:provider/connect",
            post(routes::oauth_connect::connect),
        )
        .route(
            "/v1/credentials/oauth/:provider/callback",
            get(routes::oauth_connect::callback),
        )
        .route(
            "/v1/bundles",
            get(account::list_bundles).post(account::push_bundle),
        )
        .route("/v1/bundles/:id/skill.md", get(account::bundle_skill))
        .route(
            "/v1/project",
            get(account::get_project).patch(account::patch_project),
        )
        .route("/v1/usage", get(account::usage))
        .route("/v1/usage/calls", get(account::list_calls))
        .route("/v1/usage/calls/:id", get(account::get_call))
        .route("/v1/balance", get(account::balance))
        .route("/v1/balance/topup", post(account::topup))
        // MCP
        .route(
            "/mcp",
            post(mcp::post)
                .get(mcp::not_streaming)
                .delete(mcp::not_streaming)
                // Preflight for a cross-origin agentic-web runtime calling
                // this MCP endpoint directly (Authorization + Content-Type
                // both force a preflight).
                .options(http_util::cors_preflight),
        )
        // OAuth 2.1
        .route(
            "/.well-known/oauth-authorization-server",
            get(oauth::as_metadata),
        )
        .route(
            "/.well-known/oauth-protected-resource",
            get(oauth::pr_metadata_api),
        )
        .route(
            "/.well-known/oauth-protected-resource/mcp",
            get(oauth::pr_metadata_mcp),
        )
        .route("/oauth/jwks", get(oauth::jwks))
        // Unauthenticated: tiny body cap on top of the per-address limiter.
        .route(
            "/oauth/register",
            post(oauth::register).layer(DefaultBodyLimit::max(oauth::REGISTER_BODY_LIMIT)),
        )
        .route(
            "/oauth/authorize",
            get(oauth::authorize_page).post(oauth::authorize_submit),
        )
        .route("/oauth/token", post(oauth::token))
        .route("/oauth/device/code", post(oauth::device_code))
        .route("/oauth/session", post(oauth::set_session))
        .route("/oauth/signin/email", post(oauth::signin_email))
        .route("/oauth/signin/code", post(oauth::signin_code_submit))
        .route(
            "/oauth/consent",
            get(oauth::tool_consent_page).post(oauth::tool_consent_submit),
        )
        .route(
            "/device",
            get(oauth::device_page).post(oauth::device_submit),
        )
        // Operator
        .route("/admin", get(admin::console))
        .route("/admin/api/overview", get(admin::overview))
        .route("/admin/api/orgs", post(admin::create_org))
        .route("/admin/api/projects", post(admin::create_project))
        .route("/admin/api/members", post(admin::add_member))
        .route("/admin/api/keys", post(admin::create_key))
        .route("/admin/api/byo-tools", post(admin::create_byo))
        .route("/admin/api/spread-alerts", get(admin::spread_alerts))
        .route(
            "/admin/api/spread-alerts/:id/acknowledge",
            post(admin::acknowledge_spread_alert),
        )
        .layer(DefaultBodyLimit::max(2 * 1024 * 1024))
        .with_state(st)
}

/// The static egress allowlist: provider hosts plus the hosts of configured
/// own-product and self-hosted base URLs.
pub fn egress_allowlist(
    catalog: &Catalog,
    adapter_config: &BTreeMap<String, String>,
) -> BTreeSet<String> {
    let mut hosts = catalog.egress_hosts();
    for p in catalog.providers() {
        if let Some(key) = &p.egress_host_from_config {
            if let Some(h) = adapter_config
                .get(key)
                .and_then(|u| url::Url::parse(u).ok())
                .and_then(|u| u.host_str().map(str::to_string))
            {
                hosts.insert(h);
            }
        }
    }
    hosts
}

/// The exact `host:port` of the self-hosted SearXNG instance, derived from
/// `SWITCHYARD_SEARXNG_URL` only when it is plain `http` (an internal
/// Docker-network service with no TLS cert in front of it). Empty when
/// unset or already `https`, so this is a no-op unless that specific
/// deployment actually needs the http exception. Never a wildcard, never
/// derived from any other provider's config key -- this is the one host the
/// egress client is allowed to reach over http and to resolve privately.
pub fn searxng_http_exception(adapter_config: &BTreeMap<String, String>) -> BTreeSet<String> {
    let mut hosts = BTreeSet::new();
    if let Some(u) = adapter_config.get("searxng_url").and_then(|u| url::Url::parse(u).ok()) {
        if u.scheme() == "http" {
            if let Some(host) = u.host_str() {
                let port = u.port_or_known_default().unwrap_or(80);
                hosts.insert(format!("{}:{port}", host.to_ascii_lowercase()));
            }
        }
    }
    hosts
}
