//! The public site: landing page, pricing page and docs for Toolgate as a
//! standalone product a developer can find and try without already knowing
//! it exists inside Railyard. Before this, `GET /` was unrouted (a bare
//! 404) and the only public page was `/catalog` -- there was no way to
//! learn what Toolgate is, what it costs, or how to use it without already
//! having the `curl` incantations from the README.
//!
//! Every number quoted below (tool/capability counts, free vs. paid split,
//! price range) is computed from `st.catalog` -- the same source
//! `/catalog`, `/catalog.md` and `/llms.txt` already render from -- so none
//! of it can drift out of sync with the real catalog data the way static
//! marketing copy would.

use axum::extract::State;
use axum::response::{Html, IntoResponse, Response};
use switchyard_core::ProviderKind;

use crate::http_util::{html_escape as esc, with_headers};
use crate::state::AppState;

// Tokens ported from Astryx's theme-neutral (@astryxdesign/core, MIT, local
// clone design-sources/astryx/packages/{core,themes/neutral}): dark-mode
// stops from colorDefaults in theme/tokens.stylex.ts (--color-background-*,
// --color-text-*, --color-icon-accent), the rem spacing scale from
// spacingDefaults, and the radius/type-scale tokens from radiusDefaults /
// typeScaleDefaults. Single accent (icon-accent dark #2694FE), neutral
// surfaces, no gradients, no second accent -- per
// plans/gtm/APPLE-DESIGN-RULES-2026-11-17.md.
const STYLE: &str = "
:root{
  --bg:#111112;--card:#1b1c1f;--popover:#202126;--border:rgba(223,226,229,.12);--border-strong:rgba(223,226,229,.22);
  --text:#e3e6e9;--text-2:#aeb3ba;--text-3:#6f747c;
  --accent:#2694fe;--on-accent:#ffffff;
  --r-sm:8px;--r-md:12px;--r-lg:20px;--r-pill:9999px;
  --sp-1:.25rem;--sp-2:.5rem;--sp-3:.75rem;--sp-4:1rem;--sp-5:1.25rem;--sp-6:1.5rem;--sp-8:2rem;--sp-10:2.5rem;--sp-12:3rem;
}
*{box-sizing:border-box}
body{font:16px/1.6 -apple-system,BlinkMacSystemFont,\"SF Pro Text\",system-ui,\"Helvetica Neue\",Arial,sans-serif;margin:0;background:var(--bg);color:var(--text);-webkit-font-smoothing:antialiased}
a{color:var(--accent);text-decoration:none}
a:hover{text-decoration:underline}
header{display:flex;align-items:center;gap:var(--sp-4);padding:var(--sp-4) var(--sp-6);border-bottom:1px solid var(--border);position:sticky;top:0;background:rgba(17,17,18,.9);backdrop-filter:blur(10px);z-index:5}
header strong{font-size:1.0625rem;font-weight:600;letter-spacing:-.01em}
header nav{margin-left:auto;display:flex;align-items:center;gap:var(--sp-5);font-size:.875rem;color:var(--text-2)}
header nav a{color:var(--text-2)}
header nav a:hover{color:var(--text)}
.cta{background:var(--accent);color:var(--on-accent)!important;padding:.55rem 1.1rem;border-radius:var(--r-pill);font-weight:600}
.cta:hover{text-decoration:none;opacity:.88}
main{max-width:960px;margin:0 auto;padding:0 var(--sp-6) 88px}
.eyebrow{display:inline-block;font-size:.75rem;font-weight:600;letter-spacing:.06em;text-transform:uppercase;color:var(--text-2);background:var(--card);border:1px solid var(--border);border-radius:var(--r-pill);padding:.3rem .8rem;margin-bottom:var(--sp-5)}
.hero{padding:72px 0 var(--sp-8);text-align:center}
.hero h1{font-size:2.625rem;line-height:1.15;font-weight:600;letter-spacing:-.02em;margin:0 0 var(--sp-5);color:var(--text)}
.hero p{color:var(--text-2);font-size:1.0625rem;line-height:1.5;max-width:620px;margin:0 auto var(--sp-8)}
.cta-row{display:flex;gap:var(--sp-3);justify-content:center;flex-wrap:wrap;margin-bottom:var(--sp-10)}
.video-frame{max-width:800px;margin:0 auto;border-radius:var(--r-lg);border:1px solid var(--border);background:#000;overflow:hidden;box-shadow:0 20px 60px rgba(0,0,0,.45)}
.demo-video{display:block;width:100%}
.btn{display:inline-flex;align-items:center;gap:.4rem;padding:.75rem 1.375rem;border-radius:var(--r-pill);font-weight:600;font-size:.9375rem;border:1px solid var(--border);background:var(--card);color:var(--text)}
.btn:hover{border-color:var(--border-strong);text-decoration:none}
.btn.primary{background:var(--accent);color:var(--on-accent);border-color:var(--accent)}
.btn.primary:hover{opacity:.9}
section{margin-top:72px}
section h2{font-size:.75rem;text-transform:uppercase;letter-spacing:.08em;color:var(--text-2);margin:0 0 var(--sp-6);text-align:center;font-weight:600}
h1,h3{color:var(--text)}
.steps{display:flex;flex-direction:column;gap:var(--sp-5);max-width:640px;margin:0 auto}
.step{display:flex;gap:var(--sp-4);align-items:flex-start}
.step .num{flex:0 0 28px;height:28px;border-radius:50%;background:var(--card);border:1px solid var(--border);display:flex;align-items:center;justify-content:center;font-weight:600;font-size:.8125rem;color:var(--accent)}
.step .body strong{display:block;margin-bottom:2px;font-size:.9375rem}
.step .body span{color:var(--text-2);font-size:.875rem}
.grid{display:grid;grid-template-columns:repeat(auto-fit,minmax(240px,1fr));gap:var(--sp-4)}
.card{background:var(--card);border:1px solid var(--border);border-radius:var(--r-md);padding:var(--sp-5)}
.card h3{margin:0 0 .4rem;font-size:.9375rem;font-weight:600}
.card p{margin:0;color:var(--text-2);font-size:.8438rem;line-height:1.5}
pre{background:var(--card);border:1px solid var(--border);border-radius:var(--r-md);padding:var(--sp-4);overflow:auto;font-size:.8125rem;line-height:1.55}
code{color:var(--accent);font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace}
pre code{color:inherit}
.table-scroll{overflow-x:auto;-webkit-overflow-scrolling:touch}
table{border-collapse:collapse;width:100%;font-size:.875rem;margin-top:var(--sp-2);min-width:480px}
th,td{text-align:left;padding:.65rem .7rem;border-bottom:1px solid var(--border);vertical-align:top}
th{color:var(--text-2);font-size:.75rem;text-transform:uppercase;letter-spacing:.04em;font-weight:600}
.muted{color:var(--text-2);font-size:.8438rem}
.docs h2{text-align:left;font-size:1.1875rem;text-transform:none;letter-spacing:0;font-weight:600;margin-top:48px}
.docs li{color:var(--text-2);font-size:.9375rem;line-height:1.6;margin-bottom:.4rem}
footer{border-top:1px solid var(--border);padding:var(--sp-6);text-align:center;color:var(--text-2);font-size:.8125rem;margin-top:80px}
footer a{color:var(--text-2);margin:0 .5rem}
@media (max-width:640px){
  header{padding:var(--sp-3) var(--sp-4)}
  header nav a:not(.cta){display:none}
  main{padding:0 var(--sp-4) 56px}
  .hero{padding:40px 0 var(--sp-6)}
  .hero h1{font-size:1.75rem}
  .hero p{font-size:1rem}
  .grid{grid-template-columns:1fr}
  section{margin-top:48px}
  .table-scroll{position:relative}
  .table-scroll::after{content:\"\\203A\";position:absolute;top:0;right:0;bottom:0;display:flex;align-items:center;padding:0 6px;color:var(--accent);background:linear-gradient(to right,transparent,var(--bg) 55%);pointer-events:none}
}
";

/// Real, live stats pulled from the catalog -- never hand-maintained.
/// `pub(crate)` so other route modules (e.g. `guide_mcp_pricing`) can quote
/// the same live numbers instead of hand-maintaining their own copy.
pub(crate) struct CatalogStats {
    pub(crate) capabilities: usize,
    pub(crate) tools: usize,
    pub(crate) free_tools: usize,
    pub(crate) paid_tools: usize,
    pub(crate) own_paid_tools: usize,
    pub(crate) byo_tools: usize,
    pub(crate) paid_min_micros: i64,
    pub(crate) paid_max_micros: i64,
}

pub(crate) fn catalog_stats(st: &AppState) -> CatalogStats {
    let mut free_tools = 0usize;
    let mut paid_tools = 0usize;
    let mut own_paid_tools = 0usize;
    let mut byo_tools = 0usize;
    let mut paid_min = i64::MAX;
    let mut paid_max = 0i64;
    let mut tools = 0usize;
    for t in st.catalog.tools() {
        tools += 1;
        let kind = st.catalog.provider(&t.provider).map(|p| p.kind);
        if matches!(kind, Some(ProviderKind::Byo)) {
            byo_tools += 1;
        }
        if t.price.micros == 0 {
            free_tools += 1;
        } else {
            paid_tools += 1;
            paid_min = paid_min.min(t.price.micros);
            paid_max = paid_max.max(t.price.micros);
            if matches!(kind, Some(ProviderKind::Own)) {
                own_paid_tools += 1;
            }
        }
    }
    CatalogStats {
        capabilities: st.catalog.capabilities().count(),
        tools,
        free_tools,
        paid_tools,
        own_paid_tools,
        byo_tools,
        paid_min_micros: if paid_min == i64::MAX { 0 } else { paid_min },
        paid_max_micros: paid_max,
    }
}

/// `$X.XXXX` for a quarter-cent or more, otherwise the raw micro-USD amount
/// -- same thresholds `catalog_page::price_label` already uses, so a price
/// quoted here always reads identically to the same price on `/catalog`.
pub(crate) fn fmt_price(micros: i64) -> String {
    if micros == 0 {
        return "$0".to_string();
    }
    let dollars = micros as f64 / 1_000_000.0;
    if dollars >= 0.01 {
        format!("${dollars:.4}")
    } else {
        format!("{micros} \u{b5}$")
    }
}

/// Shared header contract for every markdown-mirror route on this page set:
/// `text/markdown`, `noindex, follow` (the HTML page is what should rank),
/// `Content-Location`/`Link: rel="canonical"` back to it -- the same
/// contract `catalog_page::markdown` and Vend's `markdown_response` already
/// use, so a crawler sees one consistent pattern across every Railyard app.
pub(crate) fn markdown_response(base: &str, html_path: &str, body: String) -> Response {
    let html_url = format!("{base}{html_path}");
    let resp = ([(axum::http::header::CONTENT_TYPE, "text/markdown; charset=utf-8")], body).into_response();
    with_headers(resp, &[("X-Robots-Tag", "noindex, follow".to_string()), ("Content-Location", html_url.clone()), ("Link", format!("<{html_url}>; rel=\"canonical\""))])
}

/// Alt text for the share card every public page points at.
pub const OG_IMAGE_ALT: &str = "Scribase Toolgate — one API key for every AI tool · 18 free tools";

/// The 1200×630 share card (`GET /og.png`), same visual style as
/// scribase.com's own card. Compiled into the binary so the distroless
/// image needs no extra file. Before this, every public page shipped
/// `og:title`/`og:description` but no `og:image`, so X, Telegram, Slack and
/// LinkedIn previews rendered text-only.
pub async fn og_png() -> Response {
    static OG_PNG: &[u8] = include_bytes!("../../assets/og.png");
    let resp = ([(axum::http::header::CONTENT_TYPE, "image/png")], OG_PNG).into_response();
    with_headers(resp, &[("Cache-Control", "public, max-age=86400".to_string())])
}

/// `GET /assets/mcp-demo.mp4` -- the landing page's above-the-fold demo
/// clip: one `sk-t0-` key making 5 real MCP `tools/call`s across different
/// providers (own products first, free/public after, matching the catalog's
/// real provider order), each line priced in micro-USD before it runs.
/// Code-rendered (Remotion + the MIT-licensed snapcn `terminal-simulator`/
/// `text-reveal` components, not a screen capture), silent, H.264,
/// `faststart`, 303KB -- cheap enough to inline and autoplay. Compiled into
/// the binary like `og.png` above, same reasoning (distroless image, no
/// extra file to ship).
pub async fn mcp_demo_mp4() -> Response {
    static MCP_DEMO_MP4: &[u8] = include_bytes!("../../assets/mcp-demo.mp4");
    let resp = ([(axum::http::header::CONTENT_TYPE, "video/mp4")], MCP_DEMO_MP4).into_response();
    with_headers(resp, &[("Cache-Control", "public, max-age=86400".to_string())])
}

/// Wraps a page's body in the shared head (SEO meta, `ld+json`, dark theme)
/// and the shared header/footer nav, identically for `/`, `/pricing`,
/// `/docs` and `/catalog` (`catalog_page::html` calls this via
/// `super::site::page_shell`, hence `pub(crate)`).
pub(crate) fn page_shell(base: &str, path: &str, title: &str, description: &str, body: &str) -> String {
    let canonical = format!("{base}{path}");
    // The root path's own markdown twin is served at `/index.md`, not `/.md`
    // (`{canonical}.md` only works for a non-root path like `/pricing` or
    // `/docs`, where it is already correct) -- this is the one exception.
    let markdown_url = if path == "/" { format!("{base}/index.md") } else { format!("{canonical}.md") };
    let desc = esc(description);
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">
<meta name=\"description\" content=\"{desc}\">
<meta name=\"ai-summary\" content=\"Scribase Toolgate is one API key for every AI tool: a schema-typed catalog priced per call before it runs, with keys scoped to your org, spend caps checked before each call and billing only on success. Part of Scribase (scribase.com).\">
<link rel=\"canonical\" href=\"{canonical}\">
<link rel=\"alternate\" type=\"text/markdown\" href=\"{markdown_url}\">
<link rel=\"alternate\" type=\"text/markdown\" title=\"llms.txt\" href=\"{base}/llms.txt\">
<meta property=\"og:type\" content=\"website\">
<meta property=\"og:site_name\" content=\"Scribase Toolgate\">
<meta property=\"og:title\" content=\"{title}\">
<meta property=\"og:description\" content=\"{desc}\">
<meta property=\"og:url\" content=\"{canonical}\">
<meta property=\"og:image\" content=\"{base}/og.png\">
<meta property=\"og:image:width\" content=\"1200\">
<meta property=\"og:image:height\" content=\"630\">
<meta property=\"og:image:alt\" content=\"{OG_IMAGE_ALT}\">
<meta name=\"twitter:card\" content=\"summary_large_image\">
<meta name=\"twitter:title\" content=\"{title}\">
<meta name=\"twitter:description\" content=\"{desc}\">
<meta name=\"twitter:image\" content=\"{base}/og.png\">
<meta name=\"twitter:image:alt\" content=\"{OG_IMAGE_ALT}\">
<title>{title}</title>
<script type=\"application/ld+json\">
{{\"@context\":\"https://schema.org\",\"@type\":\"SoftwareApplication\",\"name\":\"Scribase Toolgate\",\"url\":\"{canonical}\",\"description\":\"{desc}\",\"applicationCategory\":\"DeveloperApplication\",\"operatingSystem\":\"Any\"}}
</script>
<style>{STYLE}</style></head>
<body>
<header><strong><a href=\"{base}/\" style=\"color:inherit\">Scribase Toolgate</a></strong>
<nav><a href=\"{base}/catalog\">Catalog</a><a href=\"{base}/pricing\">Pricing</a><a href=\"{base}/docs\">Docs</a><a href=\"{base}/guides/charge-for-your-mcp-server\">Guide</a><a href=\"https://scribase.com\">Scribase</a><a class=\"cta\" href=\"{base}/v1/auth/signup\">Get a key</a></nav></header>
<main>{body}</main>
<footer><a href=\"https://scribase.com/toolgate\">Scribase</a><a href=\"{base}/catalog\">Catalog</a><a href=\"{base}/pricing\">Pricing</a><a href=\"{base}/docs\">Docs</a><a href=\"{base}/guides/charge-for-your-mcp-server\">Charge for your MCP server</a><a href=\"https://scribase.com/\">Scribase home</a><a href=\"{base}/llms.txt\">llms.txt</a></footer>
</body></html>"
    )
}

// ---------------------------------------------------------------------
// Landing page (`GET /`, `GET /index.md`)
// ---------------------------------------------------------------------

pub async fn landing_html(State(st): State<AppState>) -> Response {
    let base = &st.settings.public_url;
    let s = catalog_stats(&st);
    let desc = format!(
        "One API key reaches {} AI tools across {} capabilities: your own products first, free and public APIs second, bring-your-own keys third. Every call prices itself in micro-USD before it runs.",
        s.tools, s.capabilities
    );
    let body = format!(
        "<div class=\"hero\">
<span class=\"eyebrow\">{tools} tools &middot; {caps} capabilities &middot; one key</span>
<h1>One key. Every AI tool. Priced before it runs.</h1>
<p>A schema-typed catalog of {tools} tools across {caps} capabilities behind a single key: your own products first, free and public APIs second, your own bring-your-own credentials third. Every call quotes its price in micro-USD up front, and a Mint hold means a failed call is never billed.</p>
<div class=\"cta-row\">
<a class=\"btn primary\" href=\"{base}/v1/auth/signup\">Get a key &rarr;</a>
<a class=\"btn\" href=\"{base}/catalog\">Browse the catalog</a>
</div>
<div class=\"video-frame\">
<video class=\"demo-video\" src=\"{base}/assets/mcp-demo.mp4\" autoplay muted loop playsinline preload=\"auto\" aria-label=\"One key making five MCP tool calls across different providers, each priced before it runs\"></video>
</div>
</div>

<section id=\"how\">
<h2>Live in one call</h2>
<div class=\"steps\">
<div class=\"step\"><div class=\"num\">1</div><div class=\"body\"><strong>Sign up</strong><span><code>POST /v1/auth/signup {{\"org_name\":\"acme\"}}</code> &mdash; returns an org, a default project and a full-scope key in the same response, shown once. No operator approval needed.</span></div></div>
<div class=\"step\"><div class=\"num\">2</div><div class=\"body\"><strong>Call a free tool right away</strong><span><code>Authorization: Bearer sk-t0-...</code> reaches every free/public tool immediately &mdash; no billing setup required to start.</span></div></div>
<div class=\"step\"><div class=\"num\">3</div><div class=\"body\"><strong>Browse real pricing</strong><span><a href=\"{base}/catalog\">/catalog</a> lists every tool's live price with a ready <code>curl</code> snippet; see <a href=\"{base}/pricing\">/pricing</a> for the billing model.</span></div></div>
<div class=\"step\"><div class=\"num\">4</div><div class=\"body\"><strong>Attach a balance for paid tools</strong><span>Once your project has a Mint balance, a hold is placed at the quoted price before the call and captured at that exact price on success &mdash; failures release the hold and bill nothing.</span></div></div>
<div class=\"step\"><div class=\"num\">5</div><div class=\"body\"><strong>Watch usage</strong><span><code>GET /v1/usage</code> and <code>GET /v1/usage/calls/&#123;id&#125;</code> give a hash-chained receipt of exactly what ran and what it cost.</span></div></div>
</div>
<pre>curl -X POST {base}/v1/auth/signup \\\n  -H \"Content-Type: application/json\" \\\n  -d '{{\"org_name\": \"acme\"}}'</pre>
</section>

<section>
<h2>Built for a team that doesn't want to run its own tool rail</h2>
<div class=\"grid\">
<div class=\"card\"><h3>Scoped to your org</h3><p>Every key belongs to exactly one org's one project. It can only see and spend that org's own usage and balance &mdash; never another tenant's.</p></div>
<div class=\"card\"><h3>Success-only billing</h3><p>A Mint hold is placed at quote time; only the exact price is captured on success. A failed call releases the hold and bills nothing.</p></div>
<div class=\"card\"><h3>Synchronous spend caps</h3><p>Monthly, daily, per-key and per-tool limits are checked and reserved in the request path itself, before any provider is ever called.</p></div>
<div class=\"card\"><h3>MCP, OAuth 2.1 and a CLI</h3><p>The same key reaches tools over plain HTTP, MCP's streamable <code>tools/call</code>, or the <code>sy</code> command line.</p></div>
<div class=\"card\"><h3>Own products first</h3><p>Scribase and Menivor are tried before any third-party fallback; free public APIs (Wikipedia, arXiv, SEC, registries) come next.</p></div>
<div class=\"card\"><h3>Nothing hidden</h3><p>Every price is published in the catalog before you call it. What you see in <a href=\"{base}/catalog\">/catalog</a> is what gets captured &mdash; no markup layered on after.</p></div>
</div>
</section>

<section id=\"pricing\">
<h2>Pricing</h2>
<div class=\"table-scroll\">
<table>
<tr><th>What it costs</th><th></th></tr>
<tr><td>Free &amp; public tools</td><td>$0 &mdash; {free} of {tools} tools in the catalog today</td></tr>
<tr><td>Our own products</td><td>per call, {min} to {max} ({own_paid} priced tools: Scribase, Menivor)</td></tr>
<tr><td>Bring-your-own-key tools</td><td>you supply the credential; Toolgate adds no markup on top</td></tr>
</table>
</div>
<p class=\"muted\">Full model and the exact live numbers: <a href=\"{base}/pricing\">/pricing</a>.</p>
</section>",
        tools = s.tools,
        caps = s.capabilities,
        free = s.free_tools,
        own_paid = s.own_paid_tools,
        min = fmt_price(s.paid_min_micros),
        max = fmt_price(s.paid_max_micros),
        base = base,
    );
    Html(page_shell(base, "/", "Scribase Toolgate — one key, every AI tool, priced before it runs", &desc, &body)).into_response()
}

pub async fn landing_markdown(State(st): State<AppState>) -> Response {
    let base = st.settings.public_url.clone();
    let s = catalog_stats(&st);
    let body = format!(
        "# Scribase Toolgate

> One API key reaches {tools} AI tools across {caps} capabilities: your own products first, free and public APIs second, bring-your-own keys third. Every call prices itself in micro-USD before it runs; a Mint hold means a failed call is never billed.

## Live in one call

1. **Sign up**: `POST {base}/v1/auth/signup {{\"org_name\": \"acme\"}}` -- org + default project + full-scope key in one response, shown once.
2. **Call a free tool right away**: `Authorization: Bearer sk-t0-...` reaches every free/public tool with no billing setup.
3. **Browse real pricing**: [{base}/catalog]({base}/catalog) lists every tool's live price with a `curl` snippet; [{base}/pricing]({base}/pricing) explains the model.
4. **Attach a balance for paid tools**: a Mint hold is placed at the quoted price before the call, captured exactly on success, released and unbilled on failure.
5. **Watch usage**: `GET /v1/usage` and `GET /v1/usage/calls/{{id}}` give a hash-chained receipt of what ran and what it cost.

## Why

- Every key is scoped to one org's one project -- it only ever sees and spends that org's own usage and balance.
- Billing is success-only: a hold at quote time, an exact capture on success, a free release on failure.
- Spend caps (monthly, daily, per-key, per-tool) are checked and reserved synchronously in the request path, before any provider call.
- One key reaches tools over HTTP, MCP (`tools/call`), or the `sy` CLI.
- Own products (Scribase, Menivor) are tried before any third-party fallback.

## Pricing

- Free & public tools: $0 -- {free} of {tools} tools today.
- Own products: per call, {min} to {max} ({own_paid} priced tools).
- Bring-your-own-key tools: you supply the credential, no added markup.
- Full model: [{base}/pricing]({base}/pricing).

## More

- [Catalog]({base}/catalog) ([markdown]({base}/catalog.md)): every tool, provider and live price.
- [Docs]({base}/docs): quickstart, auth, billing and metering.
- [llms.txt]({base}/llms.txt): the machine-readable index for the whole API.
- [Scribase](https://scribase.com/): the platform Toolgate is part of.
",
        tools = s.tools,
        caps = s.capabilities,
        free = s.free_tools,
        own_paid = s.own_paid_tools,
        min = fmt_price(s.paid_min_micros),
        max = fmt_price(s.paid_max_micros),
        base = base,
    );
    markdown_response(&base, "/", body)
}

// ---------------------------------------------------------------------
// Pricing page (`GET /pricing`, `GET /pricing.md`)
// ---------------------------------------------------------------------

fn pricing_table_rows(s: &CatalogStats) -> String {
    // "tool(s)" as a literal placeholder reads as unfinished copy once a
    // real count (currently 1) fills it in -- pick the real plural instead.
    let byo_noun = if s.byo_tools == 1 { "tool" } else { "tools" };
    format!(
        "| Free and public tools | $0 | {free} of {tools} tools in the catalog today (Wikipedia, arXiv, RDAP, SEC, Nominatim, SearXNG and more) |
| Our own products | per call | {min} to {max} across {own_paid} priced tools (Scribase, Menivor) |
| Bring-your-own-key tools | pass-through | {byo} {byo_noun} where you supply the credential; no markup added |
| Spend caps | - | monthly/daily project caps, per-key daily caps and per-tool daily caps, checked before the call runs |
| Hosting | - | fully hosted by Scribase; a dedicated deployment is available on Enterprise -- talk to sales |",
        free = s.free_tools,
        tools = s.tools,
        min = fmt_price(s.paid_min_micros),
        max = fmt_price(s.paid_max_micros),
        own_paid = s.own_paid_tools,
        byo = s.byo_tools,
        byo_noun = byo_noun,
    )
}

pub async fn pricing_html(State(st): State<AppState>) -> Response {
    let base = &st.settings.public_url;
    let s = catalog_stats(&st);
    let desc = "Toolgate has no subscription plans. Every call is priced in the catalog before you make it, held against your project's Mint balance, and captured at the exact price only if the call succeeds.";
    let rows: String = pricing_table_rows(&s)
        .lines()
        .map(|l| {
            let cells: Vec<&str> = l.trim_start_matches('|').trim_end_matches('|').split('|').collect();
            format!("<tr>{}</tr>", cells.iter().map(|c| format!("<td>{}</td>", c.trim())).collect::<String>())
        })
        .collect();
    let body = format!(
        "<div class=\"hero\" style=\"padding-top:40px\">
<h1>Pricing</h1>
<p>{desc} What you see in <a href=\"{base}/catalog\">/catalog</a> is exactly what gets captured &mdash; there is no separate platform markup on top.</p>
</div>
<section>
<h2>What it costs</h2>
<div class=\"table-scroll\">
<table><tr><th>Category</th><th>Price</th><th>Detail</th></tr>{rows}</table>
</div>
<p class=\"muted\">Exact per-tool prices and a ready <code>curl</code> snippet for each: <a href=\"{base}/catalog\">/catalog</a> (<a href=\"{base}/catalog.md\">markdown</a>).</p>
</section>
<section>
<h2>How billing actually works</h2>
<div class=\"grid\">
<div class=\"card\"><h3>1. Quote</h3><p>Every call is priced from the catalog's own manifest before anything runs. The price basis (per call, per success, per unit) is fixed per tool, never negotiated at request time.</p></div>
<div class=\"card\"><h3>2. Hold</h3><p>A Mint hold for the quoted amount is placed against your project's balance. Insufficient balance fails the call with <code>402</code> and a <code>topup_url</code> &mdash; nothing is captured.</p></div>
<div class=\"card\"><h3>3. Capture or release</h3><p>On a successful call, the exact price is captured to the platform's Mint revenue account. On failure, the hold is released and nothing is ever billed.</p></div>
<div class=\"card\"><h3>Caps, checked first</h3><p>Monthly, daily, per-key and per-tool spend caps are checked against already-spent amounts plus every in-flight reservation, synchronously, before the hold is even placed.</p></div>
</div>
</section>
<div class=\"cta-row\" style=\"margin-top:40px\">
<a class=\"btn primary\" href=\"{base}/v1/auth/signup\">Get a key &rarr;</a>
<a class=\"btn\" href=\"{base}/docs\">Read the docs</a>
</div>",
        desc = desc,
        base = base,
        rows = rows,
    );
    Html(page_shell(base, "/pricing", "Scribase Toolgate — pricing", desc, &body)).into_response()
}

pub async fn pricing_markdown(State(st): State<AppState>) -> Response {
    let base = st.settings.public_url.clone();
    let s = catalog_stats(&st);
    let body = format!(
        "# Scribase Toolgate pricing

Toolgate has no subscription plans. Every call is priced in the catalog before you make it, held against your project's Mint balance, and captured at the exact price only if the call succeeds. What you see at [{base}/catalog]({base}/catalog) is exactly what gets captured -- there is no separate platform markup on top.

## What it costs

| Category | Price | Detail |
|---|---|---|
{rows}

Exact per-tool prices and a ready `curl` snippet: [{base}/catalog]({base}/catalog) ([markdown]({base}/catalog.md)).

## How billing actually works

1. **Quote** -- every call is priced from the catalog's own manifest before anything runs.
2. **Hold** -- a Mint hold for the quoted amount is placed against your project's balance; insufficient balance fails with `402` and a `topup_url`, nothing captured.
3. **Capture or release** -- a successful call captures the exact price to the platform's Mint revenue account; a failed call releases the hold and bills nothing.
4. **Caps, checked first** -- monthly/daily/per-key/per-tool spend caps are checked against spend-so-far plus every in-flight reservation, synchronously, before the hold is placed.

Get a key: `POST {base}/v1/auth/signup {{\"org_name\": \"acme\"}}`. Docs: [{base}/docs]({base}/docs).
",
        base = base,
        rows = pricing_table_rows(&s),
    );
    markdown_response(&base, "/pricing", body)
}

// ---------------------------------------------------------------------
// Docs (`GET /docs`, `GET /docs.md`)
// ---------------------------------------------------------------------

pub async fn docs_html(State(st): State<AppState>) -> Response {
    let base = &st.settings.public_url;
    let s = catalog_stats(&st);
    let desc = "Quickstart, authentication, the real tool catalog and the billing/metering model for Scribase Toolgate.";
    let body = format!(
        "<div class=\"docs\">
<h1>Docs</h1>

<h2>Quickstart</h2>
<pre>curl -X POST {base}/v1/auth/signup \\\n  -H \"Content-Type: application/json\" \\\n  -d '{{\"org_name\": \"acme\"}}'\n# -&gt; &#123;\"ok\":true,\"data\":&#123;\"org\":&#123;...&#125;,\"project\":&#123;...&#125;,\"key\":\"sk-t0-...\",\"key_id\":\"...\",\"note\":\"...\"&#125;&#125;\n\ncurl {base}/v1/tools/knowledge.wikipedia.summary/call \\\n  -H \"Authorization: Bearer sk-t0-...\" \\\n  -H \"Content-Type: application/json\" \\\n  -d '{{\"input\": &#123;\"title\": \"Rust (programming language)\"&#125;&#125;'</pre>
<p class=\"muted\">The key works immediately on every free/public tool. A paid tool answers <code>402</code> with a <code>topup_url</code> until the project has a Mint balance. An <code>own_product</code> tool (<code>menivor.*</code>) falls back to this Switchyard's own platform credential when your project has none stored; if that platform credential isn't connected on this deployment yet, the same well-formed call instead answers <code>422 no_provider</code> &mdash; a deployment-connectivity gap, not a bad request. <code>GET /v1/tools/&#123;id&#125;</code> always shows the real reason under <code>routing.skipped</code>; <code>knowledge.wikipedia.summary</code> and <code>relay.chat.complete</code> are free, public and reliable for a first call.</p>

<h2>Auth</h2>
<p>Every key is a <strong>per-org scoped credential</strong>: it belongs to exactly one org's one project, created either by self-serve signup above or by <code>POST /v1/keys</code> once you hold an admin-scoped key for that project. It can only see and spend that org's own usage and balance &mdash; never another tenant's.</p>
<ul>
<li><code>GET /v1/keys</code> / <code>POST /v1/keys</code> &mdash; list or create a key, optionally narrowed with <code>scopes</code>, a <code>tool_allow</code> list and a <code>per_key_daily_cap_micros</code> cap.</li>
<li><code>PATCH /v1/keys/&#123;id&#125;</code> / <code>POST /v1/keys/&#123;id&#125;/revoke</code> &mdash; adjust or revoke a key.</li>
<li>The same key reaches Relay's OpenAI-compatible <code>/openai/v1</code> as well as Toolgate's own <code>/v1/tools</code>.</li>
<li>OAuth 2.1 (PKCE, dynamic client registration, device flow) is available at <code>/.well-known/oauth-authorization-server</code> for agent clients that cannot hold a static key.</li>
<li>Never pass a provider's own API key through a request &mdash; store it once with <code>POST /v1/credentials</code> (write-only; values are never returned) and Toolgate injects it server-side.</li>
</ul>

<h2>Tool catalog</h2>
<p>{caps} capabilities, {tools} tools as of this build ({free} free/public, {paid} priced) &mdash; generated from the same catalog manifests that back every call:</p>
<ul>
<li><a href=\"{base}/catalog\">/catalog</a> &mdash; human-browsable, with a ready <code>curl</code> snippet per tool.</li>
<li><a href=\"{base}/catalog.md\">/catalog.md</a> &mdash; the same content as markdown, for agents.</li>
<li><code>GET /v1/catalog</code> &mdash; the same data as JSON.</li>
<li><code>GET /v1/tools/search?q=</code> &mdash; search by task; <code>GET /v1/tools/&#123;id&#125;</code> &mdash; schema, price and fallback chain, spends nothing.</li>
<li><a href=\"{base}/llms.txt\">/llms.txt</a> / <a href=\"{base}/llms-full.txt\">/llms-full.txt</a> &mdash; machine-readable index for AI agents.</li>
</ul>

<h2>Billing &amp; metering</h2>
<p>Every paid call follows the same three-step lifecycle on <a href=\"{base}/pricing\">Mint</a>:</p>
<ol>
<li><strong>Hold</strong> &mdash; the quoted price is placed as a hold against the project's Mint balance before the call runs.</li>
<li><strong>Capture</strong> &mdash; on a successful call, the exact quoted amount is captured to the platform's Mint revenue account.</li>
<li><strong>Release</strong> &mdash; on failure, the hold is released and nothing is ever billed.</li>
</ol>
<p>Usage is also reported to Rago as <code>tool_call</code> events for the org's own metering dashboards. Spend caps &mdash; project monthly, project daily, per-key daily and per-tool daily &mdash; are enforced <strong>synchronously in the request path</strong>: each check adds spend-so-far plus every other in-flight (not-yet-settled) call's reservation and rejects with <code>429 cap_exceeded</code> before a hold is ever placed, so concurrent calls cannot race past a limit.</p>
<ul>
<li><code>GET /v1/balance</code> / <code>POST /v1/balance/topup</code> &mdash; current balance, spend vs. caps, start a top-up checkout.</li>
<li><code>GET /v1/usage</code> &mdash; spend grouped by tool, provider, key or day.</li>
<li><code>GET /v1/usage/calls/&#123;id&#125;</code> &mdash; one call's full record, including its hash-chained receipt.</li>
<li><code>PATCH /v1/project</code> &mdash; set <code>monthly_cap_micros</code>, <code>daily_cap_micros</code>, <code>tool_daily_caps</code> and the routing policy.</li>
</ul>
<p class=\"muted\">Building your own MCP server and want to charge for it the same way: <a href=\"{base}/guides/charge-for-your-mcp-server\">How to charge for your MCP server</a> walks the same hold/capture/release pattern with real calls against this API.</p>
</div>",
        base = base,
        caps = s.capabilities,
        tools = s.tools,
        free = s.free_tools,
        paid = s.paid_tools,
    );
    Html(page_shell(base, "/docs", "Scribase Toolgate — docs", desc, &body)).into_response()
}

pub async fn docs_markdown(State(st): State<AppState>) -> Response {
    let base = st.settings.public_url.clone();
    let s = catalog_stats(&st);
    let body = format!(
        "# Scribase Toolgate docs

## Quickstart

```
curl -X POST {base}/v1/auth/signup \\
  -H \"Content-Type: application/json\" \\
  -d '{{\"org_name\": \"acme\"}}'
# -> {{\"ok\":true,\"data\":{{\"org\":{{...}},\"project\":{{...}},\"key\":\"sk-t0-...\",\"key_id\":\"...\",\"note\":\"...\"}}}}

curl {base}/v1/tools/knowledge.wikipedia.summary/call \\
  -H \"Authorization: Bearer sk-t0-...\" \\
  -H \"Content-Type: application/json\" \\
  -d '{{\"input\": {{\"title\": \"Rust (programming language)\"}}}}'
```

The key works immediately on every free/public tool. A paid tool answers `402` with a `topup_url` until the project has a Mint balance. An `own_product` tool (`menivor.*`) falls back to this Switchyard's own platform credential when your project has none stored; if that platform credential isn't connected on this deployment yet, the same well-formed call instead answers `422 no_provider` -- a deployment-connectivity gap, not a bad request. `GET /v1/tools/{{id}}` always shows the real reason under `routing.skipped`; `knowledge.wikipedia.summary` and `relay.chat.complete` are free, public and reliable for a first call.

## Auth

Every key is a **per-org scoped credential**: it belongs to exactly one org's one project, created by self-serve signup above or by `POST /v1/keys` once you hold an admin-scoped key for that project. It can only see and spend that org's own usage and balance.

- `GET /v1/keys` / `POST /v1/keys` -- list or create a key, optionally narrowed with `scopes`, `tool_allow` and `per_key_daily_cap_micros`.
- `PATCH /v1/keys/{{id}}` / `POST /v1/keys/{{id}}/revoke` -- adjust or revoke a key.
- The same key reaches Relay's OpenAI-compatible `/openai/v1` as well as Toolgate's own `/v1/tools`.
- OAuth 2.1 (PKCE, DCR, device flow): `{base}/.well-known/oauth-authorization-server`.
- Provider credentials: `POST /v1/credentials` (write-only, never returned); never pass a provider key through a request.

## Tool catalog

{caps} capabilities, {tools} tools as of this build ({free} free/public, {paid} priced) -- generated from the real catalog manifests:

- [{base}/catalog]({base}/catalog) -- human-browsable, with a `curl` snippet per tool.
- [{base}/catalog.md]({base}/catalog.md) -- the same content as markdown.
- `GET /v1/catalog` -- the same data as JSON.
- `GET /v1/tools/search?q=` -- search by task; `GET /v1/tools/{{id}}` -- schema, price, fallback chain, spends nothing.
- [{base}/llms.txt]({base}/llms.txt) / [{base}/llms-full.txt]({base}/llms-full.txt) -- machine-readable index.

## Billing & metering

Every paid call: **hold** (quoted price held before the call) -> **capture** (exact amount captured on success) -> **release** (hold released, nothing billed, on failure). Usage is also reported to Rago as `tool_call` events.

Spend caps -- project monthly, project daily, per-key daily, per-tool daily -- are enforced **synchronously in the request path**: each check adds spend-so-far plus every in-flight reservation and rejects with `429 cap_exceeded` before a hold is placed, so concurrent calls cannot race past a limit.

- `GET /v1/balance` / `POST /v1/balance/topup`
- `GET /v1/usage` / `GET /v1/usage/calls/{{id}}` (hash-chained receipt)
- `PATCH /v1/project` -- `monthly_cap_micros`, `daily_cap_micros`, `tool_daily_caps`, routing policy

Building your own MCP server and want to charge for it the same way: [How to charge for your MCP server]({base}/guides/charge-for-your-mcp-server) walks the same hold/capture/release pattern with real calls against this API.

Pricing model: [{base}/pricing]({base}/pricing).
",
        base = base,
        caps = s.capabilities,
        tools = s.tools,
        free = s.free_tools,
        paid = s.paid_tools,
    );
    markdown_response(&base, "/docs", body)
}
