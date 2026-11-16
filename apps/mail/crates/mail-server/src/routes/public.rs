//! Unauthenticated routes: `/healthz`, the hosted unsubscribe page (RFC 8058
//! one-click POST + a human-friendly GET), and open/click tracking.

use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::get;
use axum::{Json, Router};
use mail_core::events::record_engagement;
use mail_core::tokens::{parse_unsubscribe_token, verify_click, verify_open};
use mail_core::tracking::PIXEL_GIF;
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/healthz", get(healthz))
        .route(
            "/unsubscribe/{token}",
            get(unsubscribe_page).post(unsubscribe_submit),
        )
        .route("/track/open/{id}/{sig}", get(track_open))
        .route("/track/click/{id}", get(track_click))
        .route("/llms.txt", get(llms_txt))
        .route("/robots.txt", get(robots_txt))
        // Same IndexNow key already live on scribase.com, docs.scribase.com
        // and toolgate.scribase.com, so one IndexNow submission verifies
        // ownership of every Scribase host at once.
        .route("/7f3f677310caeed6257f96d8c72c8a0c.txt", get(indexnow_key))
}

/// `GET /llms.txt` -- same convention already live on scribase.com,
/// docs.scribase.com and toolgate.scribase.com: a short machine-readable
/// index so an AI assistant or agent reading this host knows what Scribase
/// Mail is and where the real docs/API live, without guessing from HTML.
async fn llms_txt() -> Response {
    let text = "# Scribase Mail\n\n\
> A Resend-compatible transactional email API, part of Scribase (https://scribase.com/mail). Send through the same JSON shape as Resend (`POST /emails`), or hosted SMTP submission at smtp.scribase.com -- switch with one line, no code rewrite.\n\n\
## Pages\n\n\
- Dashboard: https://mail.scribase.com/dashboard/ -- sign up, domains, API keys, usage.\n\
- Docs: https://scribase.com/mail/docs\n\
- Product page: https://scribase.com/mail\n\n\
## Use it\n\n\
- API base URL: https://mail-api.scribase.com\n\
- Auth: `Authorization: Bearer sk_...` (or `sk_test_...` for test mode).\n\
- Send: `POST /emails` and `POST /emails/batch` (`Idempotency-Key` honoured), body shape matches Resend's.\n\
- SMTP: smtp.scribase.com, 587 STARTTLS or 465 TLS, user `scribase`, password = your API key -- works with Supabase custom SMTP and any SMTP-only sender.\n\
- Domains, DKIM/SPF/DMARC verification, webhooks, suppression list, usage and audit log are all under the same API key.\n\n\
## Machine-readable identity\n\n\
- robots.txt: https://mail.scribase.com/robots.txt\n";
    ([("content-type", "text/plain; charset=utf-8")], text).into_response()
}

/// `GET /robots.txt` -- allows the AI crawlers the other Scribase hosts
/// already allow (same reasoning: Scribase Mail's growth thesis depends on
/// being found and cited), disallows the per-account `/dashboard` app shell
/// and the bare API root (not meant to be crawled as content), points at
/// `llms.txt`.
async fn robots_txt() -> Response {
    let text = "User-agent: GPTBot\nAllow: /\n\n\
User-agent: ClaudeBot\nAllow: /\n\n\
User-agent: Claude-SearchBot\nAllow: /\n\n\
User-agent: OAI-SearchBot\nAllow: /\n\n\
User-agent: PerplexityBot\nAllow: /\n\n\
User-agent: Google-Extended\nAllow: /\n\n\
User-agent: Applebot-Extended\nAllow: /\n\n\
User-agent: *\nAllow: /\nDisallow: /dashboard\nDisallow: /unsubscribe\nDisallow: /track\n\n\
# llms.txt: https://mail.scribase.com/llms.txt\n";
    ([("content-type", "text/plain; charset=utf-8")], text).into_response()
}

/// `GET /7f3f677310caeed6257f96d8c72c8a0c.txt` -- IndexNow key file, same
/// key already live on scribase.com, docs.scribase.com and
/// toolgate.scribase.com. Filename is the key itself per the IndexNow spec.
async fn indexnow_key() -> Response {
    (
        [("content-type", "text/plain; charset=utf-8")],
        "7f3f677310caeed6257f96d8c72c8a0c",
    )
        .into_response()
}

async fn healthz(State(state): State<AppState>) -> Response {
    match state.store.ping().await {
        Ok(()) => {
            let relays = state.relay_pool.as_ref().map(|p| p.health());
            Json(json!({
                "ok": true,
                "service": "scribase-mail",
                "transport": if relays.is_some() { "relay-pool" } else { "relay" },
                "relays": relays,
                "oci_onboarding": state.oci.is_some(),
            }))
            .into_response()
        }
        Err(e) => {
            tracing::error!(error = %e, "healthz: database unreachable");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({ "ok": false, "error": "database unreachable" })),
            )
                .into_response()
        }
    }
}

fn page(title: &str, body: &str) -> Html<String> {
    Html(format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{title}</title>\
         <style>body{{font:16px system-ui,sans-serif;max-width:32rem;margin:4rem auto;padding:0 1rem;color:#111}}button{{font:inherit;padding:.6rem 1.2rem;border:1px solid #111;background:#111;color:#fff;border-radius:6px;cursor:pointer}}</style></head>\
         <body><h1>{title}</h1>{body}</body></html>"
    ))
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

async fn unsubscribe_page(State(state): State<AppState>, Path(token): Path<String>) -> Response {
    match parse_unsubscribe_token(&state.secret, &token) {
        Some(claim) => page(
            "Unsubscribe",
            &format!(
                "<p>Stop receiving email at <strong>{}</strong>?</p><form method=\"post\"><button type=\"submit\">Unsubscribe</button></form>",
                escape(&claim.recipient)
            ),
        )
        .into_response(),
        None => (StatusCode::NOT_FOUND, page("Link not valid", "<p>This unsubscribe link is not valid.</p>")).into_response(),
    }
}

/// Both the one-click `List-Unsubscribe=One-Click` POST and the page's form.
async fn unsubscribe_submit(State(state): State<AppState>, Path(token): Path<String>) -> Response {
    let Some(claim) = parse_unsubscribe_token(&state.secret, &token) else {
        return (
            StatusCode::NOT_FOUND,
            page(
                "Link not valid",
                "<p>This unsubscribe link is not valid.</p>",
            ),
        )
            .into_response();
    };
    // The token names the email; the email names the account whose list
    // this unsubscribe lands on.
    let suppressed = match state.store.email_by_id(claim.email_id).await {
        Ok(email) => {
            state
                .store
                .suppress(
                    email.account_id,
                    &claim.recipient,
                    "unsubscribe",
                    Some(claim.email_id),
                    None,
                )
                .await
        }
        Err(e) => Err(e),
    };
    match suppressed {
        Ok(()) => {
            tracing::info!(email = %claim.email_id, recipient = %claim.recipient, "unsubscribed");
            page(
                "Unsubscribed",
                &format!(
                    "<p><strong>{}</strong> will not receive further email.</p>",
                    escape(&claim.recipient)
                ),
            )
            .into_response()
        }
        Err(e) => {
            tracing::error!(error = %e, "unsubscribe failed");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                page("Something went wrong", "<p>Please try again later.</p>"),
            )
                .into_response()
        }
    }
}

fn pixel() -> Response {
    let mut r = PIXEL_GIF.into_response();
    r.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("image/gif"));
    r.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, private"),
    );
    r
}

async fn track_open(
    State(state): State<AppState>,
    Path((id, sig)): Path<(Uuid, String)>,
) -> Response {
    let sig = sig.trim_end_matches(".gif");
    if verify_open(&state.secret, id, sig) {
        if let Err(e) = record_engagement(&state.store, id, None).await {
            tracing::debug!(email = %id, error = %e, "open tracking record failed");
        }
    }
    pixel()
}

#[derive(Debug, Deserialize)]
struct ClickQuery {
    u: String,
    s: String,
}

async fn track_click(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Query(q): Query<ClickQuery>,
) -> Response {
    if !verify_click(&state.secret, id, &q.u, &q.s) {
        return (
            StatusCode::NOT_FOUND,
            page("Link not valid", "<p>This link is not valid.</p>"),
        )
            .into_response();
    }
    if let Err(e) = record_engagement(&state.store, id, Some(&q.u)).await {
        tracing::debug!(email = %id, error = %e, "click tracking record failed");
    }
    Redirect::temporary(&q.u).into_response()
}
