//! Static-ish HTML for the public delivery record. Plain wording, light and
//! dark via `prefers-color-scheme`, semantic tables, no scripts, no emoji.

use super::Report;

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn pct(r: f64) -> String {
    format!("{:.2}%", r * 100.0)
}

fn secs(s: f64) -> String {
    if s < 1.0 {
        format!("{} ms", (s * 1000.0).round() as i64)
    } else if s < 120.0 {
        format!("{s:.1} s")
    } else {
        format!("{:.1} min", s / 60.0)
    }
}

const CSS: &str = r#"
:root{color-scheme:light dark;--bg:#fff;--fg:#1a1a1a;--muted:#5a5a5a;--line:#d9d9d9;--ok:#1b7f3b;--warn:#8a6100;--bad:#b3261e;--card:#f6f6f6}
@media (prefers-color-scheme:dark){:root{--bg:#111;--fg:#ededed;--muted:#a8a8a8;--line:#333;--ok:#5fcf80;--warn:#e0b84c;--bad:#ff6b61;--card:#1b1b1b}}
*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--fg);font:16px/1.5 system-ui,-apple-system,Segoe UI,Roboto,sans-serif}
main{max-width:860px;margin:0 auto;padding:40px 20px 64px}h1{font-size:1.6rem;margin:0 0 4px}h2{font-size:1.1rem;margin:36px 0 10px}
.sub{color:var(--muted);margin:0 0 24px}.grid{display:grid;grid-template-columns:repeat(auto-fit,minmax(180px,1fr));gap:12px}
.card{background:var(--card);border:1px solid var(--line);border-radius:8px;padding:14px 16px}.card .k{color:var(--muted);font-size:.85rem}
.card .v{font-size:1.5rem;font-weight:600;font-variant-numeric:tabular-nums}
table{width:100%;border-collapse:collapse;font-size:.95rem}th,td{text-align:left;padding:8px 10px;border-bottom:1px solid var(--line);vertical-align:top}
th{color:var(--muted);font-weight:500}td.n{text-align:right;font-variant-numeric:tabular-nums}th.n{text-align:right}
caption{text-align:left;color:var(--muted);padding:0 0 8px}.ok{color:var(--ok)}.warn{color:var(--warn)}.fail,.listed{color:var(--bad)}.skip,.clean,.refused,.unknown{color:var(--muted)}
.notes{color:var(--muted);font-size:.9rem}.notes p{margin:4px 0}.empty{color:var(--muted)}
"#;

fn card(k: &str, v: &str) -> String {
    format!("<div class=\"card\"><div class=\"k\">{}</div><div class=\"v\">{}</div></div>", esc(k), esc(v))
}

fn summary(r: &Report) -> String {
    let mut cards = vec![card("Messages sent", &r.volume.total.to_string())];
    match &r.rates {
        Some(rates) => {
            cards.push(card("Accepted by recipient servers", &pct(rates.delivery_rate)));
            cards.push(card("Bounced", &pct(rates.bounce_rate)));
            cards.push(card("Spam complaints", &pct(rates.complaint_rate)));
        }
        None => {
            cards.push(card("Accepted by recipient servers", &r.volume.delivered.to_string()));
            cards.push(card("Bounced", &r.volume.bounced.to_string()));
            cards.push(card("Spam complaints", &r.volume.complained.to_string()));
        }
    }
    let median = r.median_accept_seconds.map(secs).unwrap_or_else(|| "no data".into());
    cards.push(card("Median time to accept", &median));
    let volume_note = if r.enough_volume {
        String::new()
    } else {
        format!(
            "<p class=\"empty\">Too little volume to publish rates: {} messages in {} days. Counts are shown instead; rates appear from {} messages.</p>",
            r.volume.total, r.window_days, r.min_volume
        )
    };
    format!("<div class=\"grid\">{}</div>{volume_note}", cards.join(""))
}

fn daily(r: &Report) -> String {
    if r.daily.is_empty() {
        return "<p class=\"empty\">No messages in this period.</p>".into();
    }
    let rows: String = r
        .daily
        .iter()
        .map(|d| {
            format!(
                "<tr><td>{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td></tr>",
                esc(&d.date), d.total, d.delivered, d.bounced, d.complained
            )
        })
        .collect();
    format!(
        "<table><caption>Per day, UTC</caption><thead><tr><th scope=\"col\">Day</th><th scope=\"col\" class=\"n\">Sent</th><th scope=\"col\" class=\"n\">Accepted</th><th scope=\"col\" class=\"n\">Bounced</th><th scope=\"col\" class=\"n\">Complaints</th></tr></thead><tbody>{rows}</tbody></table>"
    )
}

fn blocklists(r: &Report) -> String {
    if r.blocklists.is_empty() {
        return "<p class=\"empty\">No blocklist checks recorded yet.</p>".into();
    }
    let rows: String = r
        .blocklists
        .iter()
        .map(|b| {
            let word = match b.verdict.as_str() {
                "listed" => "Listed",
                "clean" => "Not listed",
                "refused" => "Check refused by list",
                _ => "Unknown",
            };
            format!(
                "<tr><td>{}</td><td>{}</td><td class=\"{}\">{}</td><td>{}</td></tr>",
                esc(&b.target), esc(&b.list), esc(&b.verdict), word, esc(&b.checked_at)
            )
        })
        .collect();
    format!(
        "<table><caption>Sending IPs and domains against public DNS blocklists</caption><thead><tr><th scope=\"col\">Target</th><th scope=\"col\">List</th><th scope=\"col\">Result</th><th scope=\"col\">Checked</th></tr></thead><tbody>{rows}</tbody></table>"
    )
}

fn auth(r: &Report) -> String {
    if r.auth.is_empty() {
        return "<p class=\"empty\">No authentication checks recorded yet.</p>".into();
    }
    let rows: String = r
        .auth
        .iter()
        .map(|a| {
            let word = match a.status.as_str() {
                "ok" => "OK",
                "warn" => "Needs attention",
                "fail" => "Failing",
                _ => "Not published",
            };
            format!(
                "<tr><td>{}</td><td>{}</td><td class=\"{}\">{}</td><td>{}</td></tr>",
                esc(&a.subject), esc(&a.check.to_uppercase().replace('_', "-")), esc(&a.status), word, esc(&a.detail)
            )
        })
        .collect();
    format!(
        "<table><caption>SPF, DKIM, DMARC, MTA-STS, TLS-RPT, BIMI and reverse DNS</caption><thead><tr><th scope=\"col\">Subject</th><th scope=\"col\">Record</th><th scope=\"col\">Status</th><th scope=\"col\">Detail</th></tr></thead><tbody>{rows}</tbody></table>"
    )
}

pub fn render(r: &Report) -> String {
    let notes: String = r.notes.iter().map(|n| format!("<p>{}</p>", esc(n))).collect();
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><meta name=\"color-scheme\" content=\"light dark\"><title>Scribase Mail delivery record</title><style>{CSS}</style></head><body><main>\
<h1>Scribase Mail delivery record</h1><p class=\"sub\">Last {} days, all accounts. Generated {}. <a href=\"/status.json\">JSON</a></p>\
<h2>Delivery</h2>{}\
<h2>Daily</h2>{}\
<h2>Blocklists</h2>{}\
<h2>Authentication</h2>{}\
<h2>Notes</h2><div class=\"notes\">{notes}</div>\
</main></body></html>",
        r.window_days,
        esc(&r.generated_at),
        summary(r),
        daily(r),
        blocklists(r),
        auth(r),
    )
}
