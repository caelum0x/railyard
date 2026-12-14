//! `/agentic-web`: Toolgate as a conforming site on the Cognizant/MIT Media
//! Lab/Mozilla/AWS "Minimum Viable Specification for a Worldwide Agentic
//! Web" (MVP Profile 0.3, <https://github.com/cognizant-ai-labs/agentic-web>).
//!
//! Three public artifacts, every one backed by the live catalog (never a
//! hand-written fixture that can drift from reality):
//!
//! - `GET /agentic-web/agent-manifest.json` -- the site manifest (s3.3):
//!   lists the one published network, its front agent, where its resolved
//!   definition lives, and the MCP endpoint a runtime calls to execute it.
//! - `GET /agentic-web/toolgate.network.json` -- the resolved network
//!   definition (Tenet One, s2): two agents. The front agent
//!   ("toolgate_gateway") asks a second agent site, the Guardian at
//!   `guardian.scribase.com`, to approve each autonomous call across origins,
//!   then calls Toolgate's own already-live `/mcp` (three
//!   meta-tools: `search_tools`, `describe_tool`, `call_tool`), so every
//!   tool call this network ever makes reaches the real, metered catalog --
//!   never a mock.
//! - `GET /agentic-web/runtime.js` -- the browser runtime (Tenet Two, s3.1):
//!   parses and validates a network, runs the agent loop against a
//!   visitor-supplied OpenAI-compatible router (BYOK, Tenet Three, s4; this
//!   site funds no inference of its own), calls the live MCP tools, and can
//!   -- after explicit per-origin consent -- load and run a second agent
//!   site's published network in the same browser tab (s3.2).
//!
//! `/agentic-web` itself is the human-and-agent-facing page that loads the
//! runtime. All three artifacts are CORS-enabled (`http_util::with_cors`)
//! so another agentic site's browser runtime can fetch them directly, per
//! s3.3's "CORS-enabled hosting" requirement and the challenge's own "be
//! callable by other agentic websites" ask.

use axum::extract::State;
use axum::http::header::CONTENT_TYPE;
use axum::response::{Html, IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

use crate::http_util::with_cors;
use crate::state::AppState;

/// `toolgate_gateway`'s MCP capability lives at the site's own already-live
/// `/mcp`. Declared as an absolute URL (not a relative one) because the
/// resolved network definition is the same JSON whether a visitor's browser
/// loaded it from `toolgate.scribase.com` directly or a peer agent site
/// loaded it as an external network (spec s3.2) -- a relative URL would
/// resolve against the *peer's* origin instead.
const MCP_TOOL_NAMES: [&str; 3] = ["search_tools", "describe_tool", "call_tool"];

/// The second agentic website in this network: the Scribase Guardian, its own
/// origin, manifest, network and MCP server
/// (`big-projects/scribase/integrations/toolgate-umpirix/guardian-site`).
/// Before the gateway spends an autonomous `call_tool`, it asks the Guardian's
/// `review_call` across origins; the Guardian judges the session's real call
/// budget and can veto. The Guardian's CORS allowlist names this site.
const GUARDIAN_ORIGIN: &str = "https://guardian.scribase.com";
const GUARDIAN_TOOL_NAMES: [&str; 1] = ["review_call"];

struct CatalogCounts {
    tools: usize,
    capabilities: usize,
    free_tools: usize,
}

fn catalog_counts(st: &AppState) -> CatalogCounts {
    let mut tools = 0usize;
    let mut free_tools = 0usize;
    for t in st.catalog.tools() {
        tools += 1;
        if t.price.micros == 0 {
            free_tools += 1;
        }
    }
    CatalogCounts { tools, capabilities: st.catalog.capabilities().count(), free_tools }
}

fn network_description(c: &CatalogCounts) -> String {
    format!(
        "Two agents on two sites: a gateway over Scribase Toolgate's live, metered tool catalog ({} tools across {} capabilities, {} free: geocoding, whois, company/SEC/LEI data, package registries, web search and more), and the Scribase Guardian at guardian.scribase.com, which must approve every autonomous call against the session's real call budget. Every call is the real one -- priced, run, and billed through the same catalog toolgate.scribase.com/catalog already serves.",
        c.tools, c.capabilities, c.free_tools
    )
}

fn network_definition(st: &AppState) -> Value {
    let base = &st.settings.public_url;
    let c = catalog_counts(st);
    json!({
        "metadata": {
            "description": network_description(&c),
            "tags": ["tools", "metered", "mcp", "toolgate"],
            "sample_queries": [
                "Geocode 1600 Amphitheatre Parkway, Mountain View",
                "Whois lookup for anthropic.com",
                "What's the latest version of the react package on npm?",
                "Look up the LEI for Anthropic PBC"
            ]
        },
        "llm_config": { "model_name": "gpt-4o-mini" },
        "tools": [
            {
                "name": "toolgate_gateway",
                "function": {
                    "description": "Finds the right live Toolgate tool for the user's request, checks its real JSON Schema and price, calls it, and reports the real result and what it cost.",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "inquiry": { "type": "string", "description": "What the user wants done, in plain words." }
                        },
                        "required": ["inquiry"]
                    }
                },
                "instructions": "You are the Scribase Toolgate gateway agent. Read the user's request. Call search_tools with a short plain-words query to find a matching tool in the live catalog. Call describe_tool on the best match to read its real JSON Schema input and its real price in micro-USD before calling it. Before every call_tool, call review_call (the Guardian, a separate agent site) with that tool's exact id and price_micros; if its verdict is veto, do not call the tool and tell the user the Guardian's reason. Only when the Guardian approves, call call_tool with that tool's exact id and input built from the user's request, matching the schema. Report the tool's provider, its real price, the Guardian's verdict, and the real result in plain language -- never invent a result, a price, or a tool that is not in the catalog. If nothing in the catalog fits the request, say so plainly instead of guessing.",
                "tools": [
                    { "url": format!("{base}/mcp"), "tools": MCP_TOOL_NAMES },
                    { "url": format!("{GUARDIAN_ORIGIN}/mcp"), "tools": GUARDIAN_TOOL_NAMES },
                    "guardian_reviewer"
                ]
            },
            {
                "name": "guardian_reviewer",
                "origin": GUARDIAN_ORIGIN,
                "external_network": format!("{GUARDIAN_ORIGIN}/guardian"),
                "function": {
                    "description": "The Scribase Guardian, a separate agent site: approves or vetoes the gateway's next autonomous tool call from the session's real call budget, by a typed judgment. Fails closed.",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "inquiry": { "type": "string", "description": "The tool id the gateway wants to call and its price." }
                        },
                        "required": ["inquiry"]
                    }
                },
                "instructions": "Call review_call with the session id, the exact tool id and its price. Report the verdict exactly as returned.",
                "tools": [
                    { "url": format!("{GUARDIAN_ORIGIN}/mcp"), "tools": GUARDIAN_TOOL_NAMES }
                ]
            }
        ]
    })
}

fn agent_manifest(st: &AppState) -> Value {
    let base = &st.settings.public_url;
    let c = catalog_counts(st);
    json!({
        "brand": { "name": "Scribase Toolgate", "tagline": "The tool rail: search, describe and call schema-typed tools on one key." },
        "networks": [
            {
                "name": "toolgate",
                "front_man": "toolgate_gateway",
                "hocon": format!("{base}/agentic-web/toolgate.network.json"),
                "description": network_description(&c),
                "tags": ["tools", "mcp", "metered", "toolgate"],
                "sample_queries": [
                    "Geocode 1600 Amphitheatre Parkway, Mountain View",
                    "Whois lookup for anthropic.com",
                    "What's the latest version of the react package on npm?"
                ]
            }
        ],
        // This site funds no inference of its own: BYOK is not optional
        // here, it is the only way the network runs (spec s4, "Optional
        // BYOK" / "Static BYOK option"). `base_url: null` means the visitor
        // supplies the full OpenAI-compatible router URL in the settings
        // panel; Toolgate never sees or stores the router credential
        // outside the visitor's own browser storage.
        "llm_router": { "base_url": Value::Null, "mock": false, "byok_router": Value::Null },
        "allowed_peers": [GUARDIAN_ORIGIN],
        "peer_policy": {
            "mode": "open",
            "deny_origins": [],
            "note": "Public agent sites are reachable like web pages; credentials and capabilities do not transfer."
        },
        "agent_mcp": {
            "url": format!("{base}/mcp"),
            "tools": MCP_TOOL_NAMES,
            "authentication": "bearer",
            "note": "Bring a Toolgate API key (sk-t0-...). Get one free: POST /v1/auth/signup {\"org_name\": \"acme\"}."
        },
        "theme": { "primary": "#5b8cff" },
        "linking": { "version": 1, "networks": { "guardian": format!("{GUARDIAN_ORIGIN}/guardian") } },
        "deployment": {
            "mode": "static",
            "self_contained_runtime": true,
            "browser_mock": false,
            "direct_byok": true,
            "direct_mcp_requires_cors": true,
            "public_mcp_facade": true
        }
    })
}

/// `GET /agentic-web/agent-manifest.json` -- spec s3.3's required public
/// manifest, CORS-enabled for cross-origin callers.
pub async fn manifest(State(st): State<AppState>) -> Response {
    with_cors(Json(agent_manifest(&st)).into_response())
}

/// `GET /agentic-web/toolgate.network.json` -- the resolved network
/// definition the manifest's `hocon` field points at, CORS-enabled.
pub async fn network(State(st): State<AppState>) -> Response {
    with_cors(Json(network_definition(&st)).into_response())
}

/// `GET /agentic-web/runtime.js` -- the browser runtime, served as a static
/// ES module with CORS enabled (a peer site MAY vendor it directly, though
/// the normal path is each site hosting/loading its own runtime per s3.1).
pub async fn runtime_js() -> Response {
    static RUNTIME_JS: &str = include_str!("../../assets/agentic-web-runtime.js");
    let resp = (
        [(CONTENT_TYPE, "text/javascript; charset=utf-8")],
        RUNTIME_JS,
    )
        .into_response();
    with_cors(resp)
}

const STYLE: &str = "
body{font:15px/1.6 system-ui,-apple-system,sans-serif;margin:0;background:#0b0e14;color:#e6e9ef}
a{color:#5b8cff;text-decoration:none}
header{display:flex;align-items:center;gap:14px;padding:16px 22px;border-bottom:1px solid #1e2430;position:sticky;top:0;background:#0b0e14;z-index:5}
header h1{font-size:15px;font-weight:600;margin:0}
header .sp{flex:1}
.iconbtn{display:inline-flex;align-items:center;justify-content:center;width:34px;height:34px;border-radius:8px;border:1px solid #1e2430;background:#121725;color:#9aa4b2;cursor:pointer}
.iconbtn:hover{color:#e6e9ef;border-color:#2a3242}
.iconbtn svg{width:16px;height:16px}
main{max-width:720px;margin:0 auto;padding:18px 20px 60px;display:flex;flex-direction:column;gap:16px}
.card{background:#121725;border:1px solid #1e2430;border-radius:12px;padding:16px}
.card h2{font-size:12px;text-transform:uppercase;letter-spacing:.5px;color:#9aa4b2;margin:0 0 10px}
.desc{color:#9aa4b2;font-size:13.5px;margin:0 0 10px}
.chips{display:flex;flex-wrap:wrap;gap:8px}
.chip{border:1px solid #1e2430;background:#0f1320;color:#9aa4b2;border-radius:999px;padding:6px 12px;font-size:12.5px;cursor:pointer}
.chip:hover{color:#e6e9ef;border-color:#2a3242}
.row{display:flex;gap:8px;align-items:center}
input[type=text],input[type=password],input[type=url]{flex:1;background:#0b0e14;border:1px solid #1e2430;border-radius:8px;color:#e6e9ef;padding:10px 12px;font-size:13.5px;font-family:inherit}
input::placeholder{color:#5b6372}
label{display:block;font-size:11.5px;color:#9aa4b2;margin:10px 0 5px;text-transform:uppercase;letter-spacing:.4px}
label:first-child{margin-top:0}
#log{display:flex;flex-direction:column;gap:10px;max-height:420px;overflow:auto}
.msg{border-radius:10px;padding:10px 12px;font-size:13.5px;line-height:1.5}
.msg.user{background:#17203a;align-self:flex-end;max-width:85%}
.msg.agent{background:#0f1320;border:1px solid #1e2430;max-width:92%}
.msg.sys{color:#6b7484;font-size:12px;font-style:normal}
.msg pre{white-space:pre-wrap;word-break:break-word;margin:0;font-size:12px;color:#8fd6ff}
.hidden{display:none !important}
.settings-field{margin-bottom:2px}
footer{color:#5b6372;font-size:12px;text-align:center;padding:18px 0}
footer a{color:#5b6372}
";

const ICON_GEAR: &str = "<path d=\"M12 15a3 3 0 100-6 3 3 0 000 6z\"/><path d=\"M19.4 13.5a7.4 7.4 0 000-3l1.6-1.3-2-3.4-1.9.6a7.6 7.6 0 00-2.6-1.5L14 2h-4l-.5 2a7.6 7.6 0 00-2.6 1.5l-1.9-.6-2 3.4L4.6 10a7.4 7.4 0 000 3L3 14.5l2 3.4 1.9-.6a7.6 7.6 0 002.6 1.5l.5 1.9h4l.5-1.9a7.6 7.6 0 002.6-1.5l1.9.6 2-3.4-1.6-1.3z\"/>";
const ICON_SEND: &str = "<path d=\"M3 11l18-8-8 18-2-7-8-3z\"/>";
const ICON_TRASH: &str = "<path d=\"M4 7h16\"/><path d=\"M9 7V4h6v3\"/><path d=\"M6 7l1 14h10l1-14\"/>";
const ICON_LINK: &str = "<path d=\"M9 15l6-6\"/><path d=\"M13 5l1-1a3.5 3.5 0 015 5l-1 1\"/><path d=\"M11 19l-1 1a3.5 3.5 0 01-5-5l1-1\"/>";
const ICON_BACK: &str = "<path d=\"M15 18l-6-6 6-6\"/>";
const ICON_CHECK: &str = "<path d=\"M20 6L9 17l-5-5\"/>";
const ICON_X: &str = "<path d=\"M18 6L6 18\"/><path d=\"M6 6l12 12\"/>";

fn icon(svg: &str) -> String {
    format!(
        "<svg viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"2\" stroke-linecap=\"round\" stroke-linejoin=\"round\">{svg}</svg>"
    )
}

/// `GET /agentic-web` -- the page a person or an agent loads to run the
/// network. Apple-style icon-only controls, no emoji, minimal copy (one
/// line per section) per the product's standing design rules.
pub async fn page() -> Response {
    let html = format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>Toolgate — Agentic Web</title>
<link rel="icon" href="/favicon.ico">
<meta name="robots" content="index,follow">
<style>{STYLE}</style>
</head>
<body>
<header>
  <a class="iconbtn" href="/" aria-label="Back to Toolgate" title="Back to Toolgate">{back}</a>
  <h1>Agentic Web</h1>
  <div class="sp"></div>
  <a class="iconbtn" href="/agentic-web/agent-manifest.json" target="_blank" aria-label="View manifest" title="agent-manifest.json">{link}</a>
  <button class="iconbtn" id="settings-toggle" aria-label="Settings" title="Settings">{gear}</button>
</header>
<main>

  <section class="card hidden" id="settings">
    <h2>Keys</h2>
    <label for="tg-key">Toolgate API key</label>
    <div class="row">
      <input type="password" id="tg-key" placeholder="sk-t0-...">
    </div>
    <label for="llm-base">LLM router (OpenAI-compatible base URL)</label>
    <input type="url" id="llm-base" placeholder="https://api.openai.com/v1">
    <label for="llm-model">Model</label>
    <input type="text" id="llm-model" placeholder="gpt-4o-mini">
    <label for="llm-key">Router API key</label>
    <input type="password" id="llm-key" placeholder="sk-...">
    <div class="row" style="margin-top:12px">
      <button class="iconbtn" id="settings-save" aria-label="Save" title="Save">{send}</button>
      <button class="iconbtn" id="settings-clear" aria-label="Clear stored keys" title="Clear stored keys">{trash}</button>
      <div class="sp"></div>
      <a href="/v1/auth/signup" target="_blank" style="font-size:12px">get a free Toolgate key</a>
    </div>
  </section>

  <section class="card">
    <h2 id="network-name">toolgate_gateway</h2>
    <p class="desc" id="network-desc">Loading the published network…</p>
    <div class="chips" id="sample-chips"></div>
  </section>

  <section class="card">
    <h2>Run</h2>
    <div id="log"></div>
    <div class="row" style="margin-top:10px">
      <input type="text" id="chat-input" placeholder="Geocode 1600 Amphitheatre Parkway" autocomplete="off">
      <button class="iconbtn" id="chat-send" aria-label="Send" title="Send">{send}</button>
    </div>
  </section>

  <section class="card">
    <h2>Load a peer agent network</h2>
    <div class="row">
      <input type="url" id="peer-url" placeholder="https://peer.example/agents/transit">
      <button class="iconbtn" id="peer-load" aria-label="Load" title="Load">{link}</button>
    </div>
  </section>

  <section class="card">
    <h2>Activity</h2>
    <div id="activity" style="font-size:12px;color:#6b7484;display:flex;flex-direction:column;gap:4px"></div>
  </section>

  <section class="card hidden" id="consent-panel">
    <h2>Allow contact</h2>
    <p class="desc" id="consent-text"></p>
    <div class="row">
      <button class="iconbtn" id="consent-allow" aria-label="Allow" title="Allow">{check}</button>
      <button class="iconbtn" id="consent-deny" aria-label="Deny" title="Deny">{x}</button>
    </div>
  </section>

</main>
<footer>
  <a href="https://github.com/cognizant-ai-labs/agentic-web" target="_blank">open agentic web spec</a>
  &middot;
  <a href="/catalog">Toolgate catalog</a>
</footer>
<script type="module" src="/agentic-web/runtime.js"></script>
</body>
</html>"#,
        STYLE = STYLE,
        back = icon(ICON_BACK),
        link = icon(ICON_LINK),
        gear = icon(ICON_GEAR),
        send = icon(ICON_SEND),
        trash = icon(ICON_TRASH),
        check = icon(ICON_CHECK),
        x = icon(ICON_X),
    );
    Html(html).into_response()
}
