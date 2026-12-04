//! `GET /guides/charge-for-your-mcp-server` (+ `.md` twin): a real answer
//! page for an MCP server author who wants to charge AI agents per call.
//!
//! Every number in the "Toolgate's own numbers" section comes from
//! `site::catalog_stats` -- the same live catalog `/catalog`, `/pricing`
//! and the landing page already render from -- so it can't drift out of
//! sync with static prose the way a hand-typed "22 tools" would. Every
//! `curl` example and its response shown below was run against the live
//! `https://toolgate.scribase.com` host and copied verbatim (ids, prices,
//! error shapes) rather than invented.
//!
//! Honesty note for future editors: Toolgate does not today operate a
//! marketplace that pays a third-party MCP author for calls routed to
//! their server -- the admin-registered "BYO tool" passthrough
//! (`switchyard-server::routes::admin::create_byo`) lets *your own org*
//! call *your own* private API through the same metered rail, it does not
//! let a stranger list a tool and collect a payout from Toolgate. This
//! page teaches the hold/capture/release + scoped-key pattern using
//! Toolgate's real, running implementation as the worked example, and
//! says plainly where an independent MCP author still needs their own
//! Dodo/Stripe account to actually collect money. Don't let that honesty
//! note drift into marketing-speak that implies a payout marketplace that
//! doesn't exist.

use axum::extract::State;
use axum::response::{Html, IntoResponse, Response};

use crate::http_util::html_escape as esc;
use crate::routes::site::{catalog_stats, fmt_price, markdown_response, page_shell};
use crate::state::AppState;

const PATH: &str = "/guides/charge-for-your-mcp-server";
const TITLE: &str = "How to charge for your MCP server — Scribase Toolgate";
const DESC: &str = "A worked pattern for metering and charging AI agents per tool call -- per-call pricing, hold/capture/release billing, scoped API keys and spend caps -- shown with real, live curl calls against Scribase Toolgate's own API, plus an honest comparison to Stripe/Metronome, Orb, Lago, OpenMeter and the x402 agent-payment standard.";

/// One FAQ entry, rendered into both the visible `<h3>/<p>` pair and the
/// `FAQPage` JSON-LD `mainEntity` array, from one source of truth so the
/// two can't say different things.
struct Faq {
    q: &'static str,
    a: &'static str,
}

const FAQS: &[Faq] = &[
    Faq {
        q: "What's the actual billing pattern for charging per tool call?",
        a: "Quote the price from your own catalog before the call runs, place a hold for that exact amount against the caller's balance, run the tool, then capture the hold on success or release it unbilled on failure. Toolgate runs this as hold \u{2192} capture \u{2192} release on every paid call; a failed call is never billed because the hold is released instead of captured.",
    },
    Faq {
        q: "How do I scope an API key to one customer so I can bill them separately?",
        a: "Issue one key per customer (or per project) and store scopes, an optional tool_allow allow-list and a per_key_daily_cap_micros cap on the key itself, then check the cap synchronously in the request path before you place a hold. Toolgate's own POST /v1/keys does exactly this; GET /v1/keys returns those fields back verbatim.",
    },
    Faq {
        q: "Do I need my own payment processor to collect money?",
        a: "Yes. Metering tells you who owes what; it doesn't move money. Toolgate's own balance top-ups run through a Dodo Payments checkout session (POST /v1/balance/topup returns a checkout_url on checkout.dodopayments.com); a capture on a successful call then settles against that balance. An independent MCP author needs the same kind of processor account behind their own hold/capture logic -- Toolgate does not yet pay out third-party MCP servers for calls it routes.",
    },
    Faq {
        q: "Should I use a general usage-billing platform like Stripe's Metronome, Orb, Lago or OpenMeter instead?",
        a: "Those platforms meter events and generate invoices well, but none of them ship the per-call JSON Schema catalog, the synchronous pre-call hold, or MCP/agent-scoped API keys with a tool_allow list -- you still build that request-path layer yourself and point it at their metering API. Toolgate ships that layer already wired to its own catalog; the pattern below is the part worth copying either way.",
    },
    Faq {
        q: "What is x402 and is it an alternative?",
        a: "x402 is an open standard for internet-native payments built around the HTTP 402 Payment Required status code, aimed at letting AI agents pay per request directly over HTTP. It's a payment primitive, not a catalog, key-scoping or spend-cap layer -- it solves a different, lower layer of the same problem.",
    },
];

/// Escapes a string for use as a JSON string literal embedded inside a
/// `<script type="application/ld+json">` block. This is deliberately *not*
/// `html_escape`: HTML-entity-escaping an apostrophe to `&#39;` would leave
/// that literal 5-character sequence inside the JSON value (`<script>`
/// content is raw text, never HTML-decoded), so a crawler parsing this
/// FAQPage would see the word "What&#39;s" instead of "What's". Only `"`,
/// `\` and control characters need JSON escaping; `<` is also escaped to
/// `<` so a literal `</script>` inside a string can never close the
/// tag early.
fn json_str_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '<' => out.push_str("\\u003c"),
            c => out.push(c),
        }
    }
    out
}

fn faqpage_jsonld() -> String {
    let entities: String = FAQS
        .iter()
        .map(|f| {
            format!(
                "{{\"@type\":\"Question\",\"name\":\"{}\",\"acceptedAnswer\":{{\"@type\":\"Answer\",\"text\":\"{}\"}}}}",
                json_str_escape(f.q),
                json_str_escape(f.a)
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    format!("{{\"@context\":\"https://schema.org\",\"@type\":\"FAQPage\",\"mainEntity\":[{entities}]}}")
}

fn faq_html() -> String {
    FAQS.iter()
        .map(|f| format!("<div class=\"card\"><h3>{}</h3><p>{}</p></div>", esc(f.q), esc(f.a)))
        .collect()
}

fn faq_markdown() -> String {
    FAQS.iter().map(|f| format!("**{}**\n\n{}\n\n", f.q, f.a)).collect()
}

pub async fn html(State(st): State<AppState>) -> Response {
    let base = &st.settings.public_url;
    let s = catalog_stats(&st);
    let jsonld = faqpage_jsonld();
    let body = format!(
        "<div class=\"hero\" style=\"padding-top:40px\">
<span class=\"eyebrow\">guide</span>
<h1>How to charge for your MCP server</h1>
<p>Per-call pricing, metering, scoped API keys and getting actually paid -- the pattern, shown with real <code>curl</code> calls against Scribase Toolgate's own live API, not a diagram.</p>
</div>

<section>
<h2>The pattern, in 4 steps</h2>
<div class=\"steps\">
<div class=\"step\"><div class=\"num\">1</div><div class=\"body\"><strong>Quote</strong><span>Before a tool runs, look up its price from your own catalog (per call, per success or per unit) and return that price to the caller -- never negotiate it at request time.</span></div></div>
<div class=\"step\"><div class=\"num\">2</div><div class=\"body\"><strong>Hold</strong><span>Place a hold for the quoted amount against the caller's balance before the tool runs. No balance, no hold, no call -- answer <code>402</code> with a top-up link instead.</span></div></div>
<div class=\"step\"><div class=\"num\">3</div><div class=\"body\"><strong>Run, then capture or release</strong><span>Run the tool. On success, capture the hold for the exact quoted amount. On failure, release the hold -- the caller is never billed for a call that didn't work.</span></div></div>
<div class=\"step\"><div class=\"num\">4</div><div class=\"body\"><strong>Scope the key, cap the spend</strong><span>Issue one API key per customer with its own scopes, an optional tool allow-list and a per-key daily spend cap, and check that cap synchronously before every hold -- not after.</span></div></div>
</div>
</section>

<section>
<h2>See it live: Toolgate's own API</h2>
<p class=\"muted\">Every response below is real, copied from <code>curl</code> against <code>{base}</code> -- no placeholders.</p>

<h3 style=\"font-size:1rem;margin:28px 0 8px\">1. A free call costs nothing and says so</h3>
<pre>curl {base}/v1/tools/knowledge.wikipedia.summary/call \\\n  -H \"Authorization: Bearer sk-t0-...\" -H \"Content-Type: application/json\" \\\n  -d '{{\"input\": {{\"title\": \"Rust (programming language)\"}}}}'\n\n# -&gt; \"meta\": {{\"call_id\":\"call_01m8z8wngf58...\",\"cost_micros\":0,\"provider\":\"wikipedia\",\"cache\":\"hit\",\"hold_id\":null,\"receipt_id\":null}}</pre>

<h3 style=\"font-size:1rem;margin:28px 0 8px\">2. A paid call with no funded balance never gets a hold placed</h3>
<pre>curl {base}/v1/tools/scribase.db.query/call \\\n  -H \"Authorization: Bearer sk-t0-...\" -H \"Content-Type: application/json\" \\\n  -d '{{\"input\": {{\"organization\":\"acme\",\"project\":\"web\",\"query\":\"select 1\"}}}}'\n\n# -&gt; 422 {{\"error\":{{\"code\":\"no_provider\",\"details\":{{\"skipped\":[{{\"provider\":\"scribase\",\"reason\":\"needs your own scribase credential -- POST /v1/credentials ...\"}}]}}}}}}</pre>
<p class=\"muted\">Nothing is spent on a rejected call -- the entitlement check runs before any hold, not after.</p>

<h3 style=\"font-size:1rem;margin:28px 0 8px\">3. The top-up checkout is a real payment session, not a stub</h3>
<pre>curl {base}/v1/balance/topup -X POST \\\n  -H \"Authorization: Bearer sk-t0-...\" -H \"Content-Type: application/json\" \\\n  -d '{{\"amount_micros\": 5000000}}'\n\n# -&gt; {{\"data\":{{\"amount_micros\":5000000,\"provider\":\"dodo\",\"checkout_url\":\"https://checkout.dodopayments.com/session/cks_...\"}}}}</pre>
<p class=\"muted\">That checkout session runs through Dodo Payments -- a real processor, not an internal ledger pretending to be one. A capture on a later successful call settles against the balance that top-up funds.</p>

<h3 style=\"font-size:1rem;margin:28px 0 8px\">4. One key per customer, with its own scopes and caps</h3>
<pre>curl {base}/v1/keys -H \"Authorization: Bearer sk-t0-...\"\n\n# -&gt; {{\"data\":[{{\"id\":\"xavnqHFc7tzz\",\"scopes\":[\"admin\"],\"tool_allow\":null,\"per_key_daily_cap_micros\":null,\"revoked_at\":null,\"spread_flagged\":false}}]}}</pre>
<p class=\"muted\"><code>POST /v1/keys</code> narrows a new key with <code>scopes</code>, a <code>tool_allow</code> list (lock a customer's key to only the tools you sold them) and <code>per_key_daily_cap_micros</code> (cap what any one key can spend per day) -- check it with <code>GET /v1/keys</code> after.</p>

<h3 style=\"font-size:1rem;margin:28px 0 8px\">5. Usage is grouped and auditable, not just a running total</h3>
<pre>curl {base}/v1/usage -H \"Authorization: Bearer sk-t0-...\"\n\n# -&gt; {{\"data\":{{\"group_by\":\"tool\",\"rows\":[{{\"group\":\"knowledge.wikipedia.summary\",\"calls\":2,\"billed_calls\":0,\"cost_micros\":0}}],\"total_calls\":2,\"total_cost_micros\":0}}}}</pre>
<p class=\"muted\"><code>GET /v1/usage/calls/&#123;id&#125;</code> returns one call's full, hash-chained receipt -- what a customer actually asks for when they dispute a charge.</p>
</section>

<section>
<h2>Toolgate's own numbers, live</h2>
<p>These are pulled from the same catalog this page's own server process serves, right now -- not typed into this paragraph by hand.</p>
<div class=\"table-scroll\">
<table>
<tr><th>What</th><th>Live value</th></tr>
<tr><td>Tools in the catalog</td><td>{tools} across {caps} capabilities</td></tr>
<tr><td>Free tools</td><td>{free} of {tools}</td></tr>
<tr><td>Priced tools</td><td>{paid}, from {min} to {max} per call</td></tr>
<tr><td>Billing lifecycle</td><td>hold at quote time &rarr; capture on success &rarr; release (unbilled) on failure</td></tr>
<tr><td>Payment processor behind top-ups</td><td>Dodo Payments (checkout.dodopayments.com)</td></tr>
</table>
</div>
<p class=\"muted\">Exact per-tool prices: <a href=\"{base}/catalog\">/catalog</a>. Full billing model: <a href=\"{base}/pricing\">/pricing</a>.</p>
</section>

<section>
<h2>Alternatives, compared honestly</h2>
<div class=\"table-scroll\">
<table>
<tr><th>Tool</th><th>What it actually gives you</th><th>What you still build yourself</th></tr>
<tr><td>Metronome (now a Stripe product)</td><td>Usage-based billing for AI/SaaS: consumption metering, credit-based pricing, multidimensional and enterprise-contract pricing models.</td><td>The per-call quote, the pre-call hold, API-key scoping and your MCP server's own request path.</td></tr>
<tr><td>Orb (withorb.com)</td><td>A billing engine for metering and invoicing usage, plus pricing-model and contract tooling (it calls itself a revenue design platform).</td><td>Same as above -- it bills what you report; it doesn't intercept or scope an MCP tool call for you.</td></tr>
<tr><td>Lago (open source)</td><td>An open-source usage-metering and billing platform -- event ingestion, invoicing, credit and spend-control features.</td><td>The MCP-specific layer: per-tool JSON Schema catalog, synchronous pre-call entitlement checks, scoped keys.</td></tr>
<tr><td>OpenMeter (now part of Kong)</td><td>An open-source usage-metering and billing platform, with a managed version shipping as Konnect Metering &amp; Billing on Kong's platform.</td><td>Same gap as Lago -- metering and invoicing, not a tool-calling-specific key/catalog layer.</td></tr>
<tr><td>x402 (x402.org)</td><td>An open standard for internet-native, agent-native payments built on the HTTP 402 status code -- a payment primitive agents can speak directly.</td><td>Everything above that primitive: a catalog, pricing per tool, API keys, spend caps and usage receipts.</td></tr>
<tr><td>Toolgate's own pattern (this page)</td><td>All of the above, already wired to a live catalog of {tools} real tools: per-call pricing, synchronous hold/capture/release, scoped keys with tool_allow and per-key caps, and hash-chained usage receipts.</td><td>Your own processor account to actually move money (see above) -- metering was never the part that collects cash.</td></tr>
</table>
</div>
</section>

<section>
<h2>Questions MCP authors actually ask</h2>
<div class=\"grid\">
{faq_html}
</div>
</section>

<script type=\"application/ld+json\">
{jsonld}
</script>

<div class=\"cta-row\" style=\"margin-top:40px\">
<a class=\"btn primary\" href=\"{base}/v1/auth/signup\">Get a key &rarr;</a>
<a class=\"btn\" href=\"{base}/docs\">Read the full docs</a>
<a class=\"btn\" href=\"{base}/catalog\">Browse the live catalog</a>
</div>",
        base = base,
        tools = s.tools,
        caps = s.capabilities,
        free = s.free_tools,
        paid = s.paid_tools,
        min = fmt_price(s.paid_min_micros),
        max = fmt_price(s.paid_max_micros),
        faq_html = faq_html(),
        jsonld = jsonld,
    );
    Html(page_shell(base, PATH, TITLE, DESC, &body)).into_response()
}

pub async fn markdown(State(st): State<AppState>) -> Response {
    let base = st.settings.public_url.clone();
    let s = catalog_stats(&st);
    let body = format!(
        "# How to charge for your MCP server

Per-call pricing, metering, scoped API keys and getting actually paid -- the pattern, shown with real `curl` calls against Scribase Toolgate's own live API.

## The pattern, in 4 steps

1. **Quote** -- look up the tool's price from your own catalog before it runs; never negotiate price at request time.
2. **Hold** -- place a hold for the quoted amount against the caller's balance before the tool runs; no balance, no hold, no call (`402` with a top-up link instead).
3. **Run, then capture or release** -- capture the hold on success for the exact quoted amount; release it, unbilled, on failure.
4. **Scope the key, cap the spend** -- one API key per customer, its own scopes, an optional tool allow-list and a per-key daily cap, checked synchronously before every hold.

## See it live: Toolgate's own API

```
# 1. A free call costs nothing and says so
curl {base}/v1/tools/knowledge.wikipedia.summary/call \\
  -H \"Authorization: Bearer sk-t0-...\" -H \"Content-Type: application/json\" \\
  -d '{{\"input\": {{\"title\": \"Rust (programming language)\"}}}}'
# -> \"meta\": {{\"cost_micros\":0,\"provider\":\"wikipedia\",\"cache\":\"hit\"}}

# 2. A paid call with no funded balance never gets a hold placed
curl {base}/v1/tools/scribase.db.query/call \\
  -H \"Authorization: Bearer sk-t0-...\" -H \"Content-Type: application/json\" \\
  -d '{{\"input\": {{\"organization\":\"acme\",\"project\":\"web\",\"query\":\"select 1\"}}}}'
# -> 422 {{\"error\":{{\"code\":\"no_provider\",\"details\":{{\"skipped\":[...]}}}}}}

# 3. The top-up checkout is a real payment session
curl {base}/v1/balance/topup -X POST \\
  -H \"Authorization: Bearer sk-t0-...\" -H \"Content-Type: application/json\" \\
  -d '{{\"amount_micros\": 5000000}}'
# -> {{\"data\":{{\"provider\":\"dodo\",\"checkout_url\":\"https://checkout.dodopayments.com/session/cks_...\"}}}}

# 4. One key per customer, with its own scopes and caps
curl {base}/v1/keys -H \"Authorization: Bearer sk-t0-...\"
# -> {{\"data\":[{{\"scopes\":[\"admin\"],\"tool_allow\":null,\"per_key_daily_cap_micros\":null}}]}}

# 5. Usage is grouped and auditable
curl {base}/v1/usage -H \"Authorization: Bearer sk-t0-...\"
# -> {{\"data\":{{\"group_by\":\"tool\",\"rows\":[...],\"total_calls\":2,\"total_cost_micros\":0}}}}
```

## Toolgate's own numbers, live

- Tools in the catalog: {tools} across {caps} capabilities ({free} free, {paid} priced, {min} to {max} per call).
- Billing lifecycle: hold at quote time -> capture on success -> release (unbilled) on failure.
- Payment processor behind top-ups: Dodo Payments (`checkout.dodopayments.com`).
- Exact per-tool prices: [{base}/catalog]({base}/catalog). Full model: [{base}/pricing]({base}/pricing).

## Alternatives, compared honestly

| Tool | What it actually gives you | What you still build yourself |
|---|---|---|
| Metronome (now a Stripe product) | Usage-based billing for AI/SaaS: metering, credit-based pricing, multidimensional and enterprise-contract models. | The per-call quote, pre-call hold, API-key scoping and your MCP server's request path. |
| Orb (withorb.com) | A billing engine for metering and invoicing usage plus pricing-model and contract tooling. | Same -- it bills what you report, it doesn't scope an MCP tool call for you. |
| Lago (open source) | An open-source usage-metering and billing platform: event ingestion, invoicing, credit/spend controls. | The MCP-specific layer: per-tool JSON Schema catalog, pre-call entitlement checks, scoped keys. |
| OpenMeter (now part of Kong) | An open-source usage-metering and billing platform, with a managed version as Konnect Metering & Billing. | Same gap as Lago. |
| x402 (x402.org) | An open standard for agent-native payments built on the HTTP 402 status code. | Everything above that primitive: catalog, pricing, API keys, spend caps, usage receipts. |
| Toolgate's own pattern (this page) | All of the above, wired to a live catalog of {tools} real tools. | Your own payment processor account to actually move money. |

## Questions MCP authors actually ask

{faq_md}

Get a key: `POST {base}/v1/auth/signup {{\"org_name\": \"acme\"}}`. Full docs: [{base}/docs]({base}/docs). Pricing model: [{base}/pricing]({base}/pricing).
",
        base = base,
        tools = s.tools,
        caps = s.capabilities,
        free = s.free_tools,
        paid = s.paid_tools,
        min = fmt_price(s.paid_min_micros),
        max = fmt_price(s.paid_max_micros),
        faq_md = faq_markdown(),
    );
    markdown_response(&base, PATH, body)
}
