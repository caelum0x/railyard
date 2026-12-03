//! Human-browsable catalog (backlog item 13): `GET /catalog` renders every
//! capability and its tools with live pricing and a copy-paste `curl`
//! snippet, reusing the same signup flow (`/v1/auth/signup`) as item 6's
//! onboarding. `GET /v1/catalog` answers the same data as JSON for tooling.

use axum::extract::State;
use axum::response::{Html, IntoResponse, Response};
use axum::Json;
use serde_json::json;
use switchyard_core::{Price, PriceBasis, ToolManifest};

use crate::http_util::html_escape as esc;
use crate::state::AppState;

fn basis_label(b: &PriceBasis) -> &'static str {
    match b {
        PriceBasis::PerCall => "call",
        PriceBasis::PerSuccess => "success",
        PriceBasis::PerResult => "result",
        PriceBasis::PerUnit => "unit",
    }
}

fn price_label(p: &Price) -> String {
    if p.micros == 0 {
        return "free".to_string();
    }
    let dollars = p.micros as f64 / 1_000_000.0;
    let unit = p.unit.as_deref().unwrap_or_else(|| basis_label(&p.basis));
    if dollars >= 0.01 {
        format!("${dollars:.4} / {unit}")
    } else {
        format!("{} \u{b5}$ / {unit}", p.micros)
    }
}

/// A copy-paste `curl` snippet. The example input comes from the catalog's
/// own `example_input` (the manifest's documented example when one exists,
/// otherwise a schema-derived placeholder for every required field) so a
/// real developer pasting this straight from `/catalog` gets a real response
/// instead of an opaque `422 invalid_input` on a tool that requires fields --
/// a bare `{"input": {}}` failed this for most of the catalog (13/27 tools
/// ship a manifest example; most of the rest still have required fields).
fn curl_snippet(base: &str, tool: &ToolManifest, catalog: &switchyard_catalog::Catalog) -> String {
    let input = catalog.example_input(&tool.id);
    let input_json = serde_json::to_string(&input).unwrap_or_else(|_| "{}".to_string());
    format!(
        "curl {base}/v1/tools/{}/call \\\n  -H \"Authorization: Bearer sk-t0-...\" \\\n  -H \"Content-Type: application/json\" \\\n  -d '{{\"input\": {input_json}}}'",
        tool.id
    )
}

fn catalog_json(st: &AppState) -> serde_json::Value {
    let caps: Vec<serde_json::Value> = st
        .catalog
        .capabilities()
        .map(|c| {
            let tools: Vec<serde_json::Value> = st
                .catalog
                .tools_for_capability(&c.id)
                .iter()
                .map(|t| json!({ "id": t.id, "provider": t.provider, "title": t.title, "side_effect": t.side_effect.as_str(), "price_micros": t.price.micros, "price_basis": basis_label(&t.price.basis), "price_label": price_label(&t.price) }))
                .collect();
            json!({ "id": c.id, "title": c.title, "description": c.description, "tags": c.tags, "tools": tools })
        })
        .collect();
    json!({ "base_url": st.settings.public_url, "capabilities": caps, "signup_url": format!("{}/v1/auth/signup", st.settings.public_url) })
}

pub async fn as_json(State(st): State<AppState>) -> Response {
    Json(catalog_json(&st)).into_response()
}

/// Renders `/catalog`'s real content as markdown, straight from the same
/// `st.catalog` data `html()` below renders from (not a hand-copied
/// duplicate, so the two can never drift) -- for AI crawlers/agents that
/// read markdown far more reliably than rendered HTML. Same pattern already
/// shipped for scribase.com/homeplan (`plans/scribase.md`/`plans/homeplan.md`
/// 2026-11-06 entries).
pub(crate) fn catalog_markdown(st: &AppState) -> String {
    let base = &st.settings.public_url;
    let mut sections = String::new();
    for c in st.catalog.capabilities() {
        let tools = st.catalog.tools_for_capability(&c.id);
        if tools.is_empty() {
            continue;
        }
        let mut rows = String::new();
        let mut snippets = String::new();
        for t in &tools {
            rows.push_str(&format!(
                "| `{}` | {} | {} | {} |\n",
                t.id,
                t.provider,
                t.side_effect.as_str(),
                price_label(&t.price),
            ));
            // Same real example-derived snippet `/catalog` (HTML) already
            // renders per tool -- without this, an agent reading only this
            // markdown page has to guess field names from the prose alone
            // (e.g. `domain.dns.lookup`'s real field is `name`, not the
            // `domain` its id would suggest) and gets a 422 on a
            // well-intentioned first try. Keeping both renderers reading
            // the same `curl_snippet()`/`example_input()` means they can
            // never drift apart again.
            snippets.push_str(&format!(
                "`{}`:\n```\n{}\n```\n\n",
                t.id,
                curl_snippet(base, t, &st.catalog),
            ));
        }
        sections.push_str(&format!(
            "## {}\n\n{}\n\n| Tool | Provider | Effect | Price |\n|---|---|---|---|\n{}\n{}",
            c.title, c.description, rows, snippets,
        ));
    }
    format!(
        "# Scribase Toolgate catalog\n\n\
One `sk-t0-` key reaches every tool below: our own products first, then free \
and public routes, then your own keys. Every call names its cost in \
micro-USD up front; failures are never billed.\n\n\
Get a key: `POST {base}/v1/auth/signup {{\"org_name\": \"acme\"}}` -- no \
operator in the loop, returns a full-scope key in the same response.\n\n\
{sections}\n\
## Related\n\n\
- [llms.txt]({base}/llms.txt): the machine-readable index for this whole API.\n\
- [openapi.json]({base}/openapi.json): the full OpenAPI 3.1 spec.\n"
    )
}

/// `GET /catalog.md` -- markdown mirror of `/catalog`, headers per the
/// shared mirror contract (`text/markdown`, `noindex, follow`,
/// `Content-Location`/`Link: rel="canonical"` back to the real HTML page).
pub async fn markdown(State(st): State<AppState>) -> Response {
    let base = st.settings.public_url.clone();
    let html_url = format!("{base}/catalog");
    let body = catalog_markdown(&st);
    let mut resp = (
        [(
            axum::http::header::CONTENT_TYPE,
            "text/markdown; charset=utf-8",
        )],
        body,
    )
        .into_response();
    let headers = resp.headers_mut();
    headers.insert(
        "X-Robots-Tag",
        axum::http::HeaderValue::from_static("noindex, follow"),
    );
    if let Ok(location) = axum::http::HeaderValue::from_str(&html_url) {
        headers.insert("Content-Location", location);
    }
    if let Ok(link) = axum::http::HeaderValue::from_str(&format!("<{html_url}>; rel=\"canonical\"")) {
        headers.insert("Link", link);
    }
    resp
}

/// `GET /catalog` -- same shared Astryx shell (`site::page_shell`) as `/`,
/// `/pricing` and `/docs` now use: a header/nav identical to every other
/// public page (before this, `/catalog` was the one page excluded from
/// `page_shell`, with its own dark theme, its own accent blue and no way
/// back to `/`/`/pricing`/`/docs` short of the footer or the browser back
/// button), each tool table wrapped in `.table-scroll` so it scrolls
/// instead of hard-clipping on a 390px phone (the one mobile overflow case
/// `/`/`/pricing` already handle that this page didn't), and a clean
/// `.btn primary` "Get a key" CTA in place of the raw developer-text
/// `Get a key -- POST /v1/auth/signup` button `/`/`/pricing` never used.
pub async fn html(State(st): State<AppState>) -> Response {
    let base = &st.settings.public_url;
    let mut sections = String::new();
    for c in st.catalog.capabilities() {
        let tools = st.catalog.tools_for_capability(&c.id);
        let mut rows = String::new();
        for t in &tools {
            rows.push_str(&format!(
                "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td><pre style=\"white-space:pre-wrap;max-width:420px\">{}</pre></td></tr>",
                esc(&t.id),
                esc(&t.provider),
                esc(t.side_effect.as_str()),
                esc(&price_label(&t.price)),
                esc(&curl_snippet(base, t, &st.catalog)),
            ));
        }
        if rows.is_empty() {
            continue;
        }
        sections.push_str(&format!(
            "<h2>{}</h2><p class=\"muted\">{}</p><div class=\"table-scroll\"><table><thead><tr><th>Tool</th><th>Provider</th><th>Effect</th><th>Price</th><th>Call it</th></tr></thead><tbody>{}</tbody></table></div>",
            esc(&c.title),
            esc(&c.description),
            rows,
        ));
    }
    let desc = "One API key reaches every AI tool: Scribase's own products first, then free and public routes, then your own keys. Every call prices in micro-USD up front; failures are never billed.";
    let body = format!(
        "<div class=\"docs\">
<h1>Catalog</h1>
<p>One <code>sk-t0-</code> key reaches every tool below: our own products first, then free and public routes, then your own keys. Every call names its cost in micro-USD up front; failures are never billed.</p>
<p><a class=\"btn primary\" href=\"{base}/v1/auth/signup\">Get a key &rarr;</a> &nbsp; <a href=\"{base}/catalog.md\">catalog.md</a> &nbsp; <a href=\"{base}/llms.txt\">llms.txt</a> &nbsp; <a href=\"{base}/openapi.json\">openapi.json</a></p>
{sections}
</div>",
        base = base,
        sections = sections,
    );
    Html(super::site::page_shell(
        base,
        "/catalog",
        "Scribase Toolgate catalog — every tool and its live price",
        desc,
        &body,
    ))
    .into_response()
}
