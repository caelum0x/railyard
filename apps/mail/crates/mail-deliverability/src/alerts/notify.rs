//! Alert delivery: webhook URL(s) and email over SMTP (lettre) or over an HTTP
//! sender (Resend-shaped `POST /emails`, e.g. our own mail-server).

use lettre::address::{Address, Envelope};
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::{Tls, TlsParameters};
use lettre::{AsyncSmtpTransport, AsyncTransport, Tokio1Executor};
use serde_json::{json, Value};
use time::format_description::well_known::{Rfc2822, Rfc3339};
use time::OffsetDateTime;

use super::Transition;
use crate::config::{EmailAlert, EmailSender};
use crate::state::AppState;

fn now_rfc3339() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_else(|_| "unknown".into())
}

async fn webhook(state: &AppState, url: &str, payload: &Value) -> Result<(), String> {
    let resp = state
        .http
        .post(url)
        .json(payload)
        .send()
        .await
        .map_err(|e| format!("{url}: {e}"))?;
    if resp.status().is_success() {
        Ok(())
    } else {
        Err(format!("{url}: HTTP {}", resp.status()))
    }
}

fn raw_message(email: &EmailAlert, subject: &str, body: &str) -> String {
    let date = OffsetDateTime::now_utc()
        .format(&Rfc2822)
        .unwrap_or_default();
    format!(
        "From: {from}\r\nTo: {to}\r\nSubject: {subject}\r\nDate: {date}\r\nMessage-ID: <{id}@scribase-mail-deliverability>\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{body}\r\n",
        from = email.from,
        to = email.to,
        id = uuid::Uuid::new_v4(),
    )
}

async fn smtp(
    email: &EmailAlert,
    host: &str,
    port: u16,
    user: &Option<String>,
    pass: &Option<String>,
    tls: bool,
    raw: &str,
) -> Result<(), String> {
    let mut builder = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(host).port(port);
    builder = if tls {
        let params = TlsParameters::new(host.to_string()).map_err(|e| format!("tls: {e}"))?;
        builder.tls(Tls::Required(params))
    } else {
        builder.tls(Tls::None)
    };
    if let (Some(u), Some(p)) = (user, pass) {
        builder = builder.credentials(Credentials::new(u.clone(), p.clone()));
    }
    let transport = builder.build();
    let from: Address = email.from.parse().map_err(|e| format!("from: {e}"))?;
    let to: Address = email.to.parse().map_err(|e| format!("to: {e}"))?;
    let envelope = Envelope::new(Some(from), vec![to]).map_err(|e| format!("envelope: {e}"))?;
    transport
        .send_raw(&envelope, raw.as_bytes())
        .await
        .map(|_| ())
        .map_err(|e| format!("smtp {host}:{port}: {e}"))
}

async fn http_mail(state: &AppState, email: &EmailAlert, url: &str, token: &str, subject: &str, body: &str) -> Result<(), String> {
    let payload = json!({ "from": email.from, "to": [email.to], "subject": subject, "text": body });
    let resp = state
        .http
        .post(url)
        .bearer_auth(token)
        .json(&payload)
        .send()
        .await
        .map_err(|e| format!("{url}: {e}"))?;
    if resp.status().is_success() {
        Ok(())
    } else {
        Err(format!("{url}: HTTP {}", resp.status()))
    }
}

async fn email(state: &AppState, cfg: &EmailAlert, subject: &str, body: &str) -> Result<(), String> {
    match &cfg.sender {
        EmailSender::Smtp {
            host,
            port,
            user,
            pass,
            tls,
        } => smtp(cfg, host, *port, user, pass, *tls, &raw_message(cfg, subject, body)).await,
        EmailSender::Http { url, token } => http_mail(state, cfg, url, token, subject, body).await,
    }
}

/// Deliver one transition to every configured channel. Returns the channels
/// that succeeded and a combined error string for the ones that did not.
pub async fn send(
    state: &AppState,
    transition: Transition,
    key: &str,
    severity: &str,
    message: &str,
    details: &Value,
) -> (Vec<String>, Option<String>) {
    let payload = json!({
        "service": "scribase-mail",
        "source": "mail-deliverability",
        "transition": transition.as_str(),
        "key": key,
        "severity": severity,
        "message": message,
        "details": details,
        "at": now_rfc3339(),
    });
    let mut via = Vec::new();
    let mut errors = Vec::new();
    for url in &state.cfg.alert.webhook_urls {
        match webhook(state, url, &payload).await {
            Ok(()) => via.push(format!("webhook:{url}")),
            Err(e) => errors.push(e),
        }
    }
    if let Some(cfg) = &state.cfg.alert.email {
        let subject = format!("[Scribase Mail] {} {}: {}", severity.to_uppercase(), transition.as_str(), key);
        let body = format!("{message}\n\nkey: {key}\nseverity: {severity}\nat: {}\ndetails: {details}\n", now_rfc3339());
        match email(state, cfg, &subject, &body).await {
            Ok(()) => via.push(format!("email:{}", cfg.to)),
            Err(e) => errors.push(e),
        }
    }
    let err = (!errors.is_empty()).then(|| errors.join("; "));
    (via, err)
}
