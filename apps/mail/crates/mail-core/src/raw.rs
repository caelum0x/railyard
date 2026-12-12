//! Enqueue a message the client already finished (SMTP submission, hook
//! relays): the RFC 5322 bytes are stored verbatim and the worker signs and
//! sends them as-is. We keep the client's `Message-ID` and read `To`/`Cc`
//! from the headers for display and webhooks only; the envelope recipients
//! passed in are what actually gets delivered.

use mail_types::SenderApprover;
use uuid::Uuid;

use crate::address::{normalize, Mailbox};
use crate::config::CoreConfig;
use crate::enqueue::{check_account, resolve_domain, Caller};
use crate::error::{CoreError, Result};
use crate::model::{Email, Tag};
use crate::policy::{self, SendInput};
use crate::store::{NewEmailRow, PgStore};

/// Largest raw message accepted (headers + body), matching the attachment
/// budget of the JSON API.
pub const MAX_RAW_BYTES: usize = CoreConfig::MAX_ATTACHMENT_BYTES;

/// Unfolded `(name, value)` header pairs in order of appearance.
pub fn parse_headers(raw: &[u8]) -> Result<Vec<(String, String)>> {
    let header_end = find_header_end(raw);
    let text = std::str::from_utf8(&raw[..header_end])
        .map_err(|_| CoreError::validation("message headers must be ASCII/UTF-8"))?;
    let mut out: Vec<(String, String)> = Vec::new();
    for line in text.split_inclusive('\n') {
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            continue;
        }
        if line.starts_with([' ', '\t']) {
            if let Some((_, value)) = out.last_mut() {
                value.push(' ');
                value.push_str(line.trim());
                continue;
            }
            return Err(CoreError::validation(
                "message starts with a continuation line",
            ));
        }
        let (name, value) = line
            .split_once(':')
            .ok_or_else(|| CoreError::validation(format!("malformed header line `{line}`")))?;
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_graphic() && c != ':') {
            return Err(CoreError::validation(format!(
                "malformed header name `{name}`"
            )));
        }
        out.push((name.to_string(), value.trim().to_string()));
    }
    Ok(out)
}

/// Byte offset of the blank line that ends the header block (or the end of
/// the message when there is no body).
fn find_header_end(raw: &[u8]) -> usize {
    raw.windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|i| i + 2)
        .or_else(|| raw.windows(2).position(|w| w == b"\n\n").map(|i| i + 1))
        .unwrap_or(raw.len())
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

/// Split an address-list header on commas that are outside quotes and
/// angle brackets.
pub fn split_address_list(value: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let (mut quoted, mut depth) = (false, 0i32);
    for c in value.chars() {
        match c {
            '"' => quoted = !quoted,
            '<' if !quoted => depth += 1,
            '>' if !quoted => depth -= 1,
            ',' if !quoted && depth <= 0 => {
                if !current.trim().is_empty() {
                    out.push(current.trim().to_string());
                }
                current.clear();
                continue;
            }
            _ => {}
        }
        current.push(c);
    }
    if !current.trim().is_empty() {
        out.push(current.trim().to_string());
    }
    out
}

fn header_mailboxes(headers: &[(String, String)], name: &str) -> Vec<String> {
    header(headers, name)
        .map(split_address_list)
        .unwrap_or_default()
        .iter()
        .filter_map(|m| Mailbox::parse(m).ok())
        .map(|m| m.to_header())
        .collect()
}

/// Validate and queue a finished message for `envelope_rcpts`. `tags` are
/// recorded on the email (e.g. `source=smtp`) and show up in webhooks.
///
/// `approver`, when given, approves the `From:` address on the outbound
/// relay before the message is queued (see [`mail_types::SenderApprover`]
/// and `enqueue::enqueue`, which has the same gap for `POST /emails`).
pub async fn enqueue_raw(
    store: &PgStore,
    cfg: &CoreConfig,
    caller: &Caller,
    raw: &[u8],
    envelope_rcpts: &[String],
    tags: Vec<Tag>,
    approver: Option<&dyn SenderApprover>,
) -> Result<Email> {
    if raw.is_empty() {
        return Err(CoreError::validation("message is empty"));
    }
    if raw.len() > MAX_RAW_BYTES {
        return Err(CoreError::validation("message exceeds the 40MB limit"));
    }
    let headers = parse_headers(raw)?;
    let from_raw = header(&headers, "From")
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| CoreError::MissingField("From".into()))?;
    let from = Mailbox::parse(from_raw)?;
    let from_domain = from.domain();
    if caller
        .restricted_domain
        .as_ref()
        .is_some_and(|d| d != &from_domain)
    {
        return Err(CoreError::DomainRestricted(
            caller.restricted_domain.clone().unwrap_or_default(),
        ));
    }
    let rcpts: Vec<String> = envelope_rcpts
        .iter()
        .map(|r| Mailbox::parse(r).map(|m| m.address))
        .collect::<Result<_>>()?;
    if rcpts.is_empty() {
        return Err(CoreError::MissingField("recipients".into()));
    }
    if rcpts.len() > CoreConfig::MAX_RECIPIENTS {
        return Err(CoreError::validation(format!(
            "at most {} recipients per message",
            CoreConfig::MAX_RECIPIENTS
        )));
    }
    check_account(store, caller).await?;
    let domain = resolve_domain(store, cfg, caller, &from_domain).await?;
    if let (Some(approver), false, Some(domain)) = (approver, caller.test, domain.as_ref()) {
        if domain.is_verified() {
            approver.ensure_sender(&from.address).await;
        }
    }
    let domain_id = domain.as_ref().map(|d| d.id);
    let subject = header(&headers, "Subject").unwrap_or_default().to_string();
    policy::enforce(
        store,
        cfg,
        caller,
        &SendInput {
            from_header: from_raw,
            from_domain: &from_domain,
            domain: domain.as_ref(),
            rcpts: &rcpts,
            subject: &subject,
            html: None,
            text: None,
            attachments: &[],
            raw: Some(raw),
            size_bytes: raw.len(),
        },
    )
    .await?;

    let suppressed = store.suppressed_among(caller.account_id, &rcpts).await?;
    let pending: Vec<String> = rcpts
        .iter()
        .filter(|r| !suppressed.contains(&normalize(r)))
        .cloned()
        .collect();
    if pending.is_empty() {
        return Err(CoreError::Suppressed(rcpts[0].clone()));
    }

    let id = Uuid::new_v4();
    let message_id = header(&headers, "Message-ID")
        .map(str::trim)
        .filter(|m| !m.is_empty() && m.len() <= 998)
        .map(str::to_string)
        .unwrap_or_else(|| format!("<{id}@{from_domain}>"));
    let row = NewEmailRow {
        id,
        account_id: caller.account_id,
        test: caller.test,
        api_key_id: caller.api_key_id,
        domain_id,
        from_address: from.to_header(),
        to: header_mailboxes(&headers, "To"),
        cc: header_mailboxes(&headers, "Cc"),
        bcc: Vec::new(),
        reply_to: header_mailboxes(&headers, "Reply-To"),
        subject,
        html: None,
        text: None,
        headers: serde_json::Map::new(),
        tags,
        attachments: Vec::new(),
        message_id,
        pending_rcpts: pending,
        scheduled_at: None,
        raw_message: Some(raw.to_vec()),
    };
    let recipients = row.pending_rcpts.len() as i64;
    let email = store.insert_email(row).await?;
    store
        .bump_usage(caller.account_id, caller.test, recipients)
        .await?;
    Ok(email)
}
