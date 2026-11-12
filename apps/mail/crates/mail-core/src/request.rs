//! The Resend-compatible `POST /emails` request body and everything that
//! can be validated about it without touching the database.

use base64::Engine;
use serde::Deserialize;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::address::Mailbox;
use crate::config::CoreConfig;
use crate::enqueue::Caller;
use crate::error::{CoreError, Result};
use crate::model::{Attachment, Tag};
use crate::store::NewEmailRow;
use crate::timefmt::parse_scheduled_at;

/// `string | string[]` as Resend accepts it.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(untagged)]
pub enum OneOrMany {
    One(String),
    Many(Vec<String>),
    #[default]
    None,
}

impl OneOrMany {
    pub fn into_vec(self) -> Vec<String> {
        match self {
            Self::One(s) => vec![s],
            Self::Many(v) => v,
            Self::None => Vec::new(),
        }
    }
}

/// Resend-compatible `POST /emails` body.
#[derive(Debug, Clone, Deserialize, Default)]
pub struct SendRequest {
    pub from: Option<String>,
    #[serde(default)]
    pub to: OneOrMany,
    pub subject: Option<String>,
    pub html: Option<String>,
    pub text: Option<String>,
    #[serde(default)]
    pub cc: OneOrMany,
    #[serde(default)]
    pub bcc: OneOrMany,
    #[serde(default)]
    pub reply_to: OneOrMany,
    pub scheduled_at: Option<String>,
    #[serde(default)]
    pub headers: serde_json::Map<String, serde_json::Value>,
    #[serde(default)]
    pub attachments: Vec<AttachmentInput>,
    #[serde(default)]
    pub tags: Vec<Tag>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AttachmentInput {
    pub filename: Option<String>,
    pub content: Option<String>,
    pub path: Option<String>,
    pub content_type: Option<String>,
    pub cid: Option<String>,
}

/// A fully validated request, ready to insert. Produced by [`validate`].
pub struct Prepared {
    pub row: NewEmailRow,
}

/// The parsed address fields of a request.
struct Addresses {
    from: Mailbox,
    to: Vec<Mailbox>,
    cc: Vec<Mailbox>,
    bcc: Vec<Mailbox>,
    reply_to: Vec<Mailbox>,
}

/// Validate everything that does not need the database.
pub fn validate(req: SendRequest, caller: &Caller) -> Result<(Prepared, String)> {
    let addresses = validate_addresses(&req, caller)?;
    let from_domain = addresses.from.domain();
    let subject = validate_subject_and_body(&req)?;
    validate_tags(&req.tags)?;
    let headers = validate_headers(req.headers)?;
    let attachments = validate_attachments(req.attachments)?;
    let scheduled_at = match req
        .scheduled_at
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => Some(validate_schedule(parse_scheduled_at(raw)?)?),
        None => None,
    };

    let id = Uuid::new_v4();
    let a = &addresses;
    let pending_rcpts: Vec<String> =
        a.to.iter()
            .chain(&a.cc)
            .chain(&a.bcc)
            .map(|m| m.address.clone())
            .collect();
    let row = NewEmailRow {
        id,
        account_id: caller.account_id,
        test: caller.test,
        api_key_id: caller.api_key_id,
        domain_id: None,
        from_address: a.from.to_header(),
        to: a.to.iter().map(Mailbox::to_header).collect(),
        cc: a.cc.iter().map(Mailbox::to_header).collect(),
        bcc: a.bcc.iter().map(Mailbox::to_header).collect(),
        reply_to: a.reply_to.iter().map(Mailbox::to_header).collect(),
        subject,
        html: req.html.filter(|s| !s.is_empty()),
        text: req.text.filter(|s| !s.is_empty()),
        headers,
        tags: req.tags,
        attachments,
        message_id: format!("<{id}@{from_domain}>"),
        pending_rcpts,
        scheduled_at,
        raw_message: None,
    };
    Ok((Prepared { row }, from_domain))
}

fn validate_addresses(req: &SendRequest, caller: &Caller) -> Result<Addresses> {
    let from_raw = req
        .from
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| CoreError::MissingField("from".into()))?;
    let from = Mailbox::parse(from_raw)?;
    if let Some(restricted) = &caller.restricted_domain {
        if restricted != &from.domain() {
            return Err(CoreError::DomainRestricted(restricted.clone()));
        }
    }
    let to = parse_list(req.to.clone().into_vec(), "to")?;
    if to.is_empty() {
        return Err(CoreError::MissingField("to".into()));
    }
    if to.len() > CoreConfig::MAX_RECIPIENTS {
        return Err(CoreError::validation(format!(
            "`to` may contain at most {} addresses",
            CoreConfig::MAX_RECIPIENTS
        )));
    }
    Ok(Addresses {
        from,
        to,
        cc: parse_list(req.cc.clone().into_vec(), "cc")?,
        bcc: parse_list(req.bcc.clone().into_vec(), "bcc")?,
        reply_to: parse_list(req.reply_to.clone().into_vec(), "reply_to")?,
    })
}

/// Returns the validated subject; requires `html` or `text`.
fn validate_subject_and_body(req: &SendRequest) -> Result<String> {
    let subject = req
        .subject
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| CoreError::MissingField("subject".into()))?;
    if subject.chars().any(|c| c == '\r' || c == '\n') {
        return Err(CoreError::validation(
            "`subject` must not contain line breaks",
        ));
    }
    if req.html.as_deref().is_none_or(str::is_empty)
        && req.text.as_deref().is_none_or(str::is_empty)
    {
        return Err(CoreError::MissingField("html or text".into()));
    }
    Ok(subject.to_string())
}

fn parse_list(raw: Vec<String>, field: &str) -> Result<Vec<Mailbox>> {
    raw.iter()
        .map(|s| Mailbox::parse(s).map_err(|e| CoreError::validation(format!("`{field}`: {e}"))))
        .collect()
}

fn validate_schedule(at: OffsetDateTime) -> Result<OffsetDateTime> {
    let now = OffsetDateTime::now_utc();
    if (at - now).whole_seconds() > CoreConfig::MAX_SCHEDULE_AHEAD_SECS {
        return Err(CoreError::validation(
            "`scheduled_at` is too far in the future (max 30 days)",
        ));
    }
    Ok(at)
}

fn validate_tags(tags: &[Tag]) -> Result<()> {
    let ok = |s: &str| {
        !s.is_empty()
            && s.len() <= 256
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    };
    for t in tags {
        if !ok(&t.name) || !ok(&t.value) {
            return Err(CoreError::validation(
                "Tags must be ASCII letters, numbers, underscores or dashes, at most 256 characters",
            ));
        }
    }
    Ok(())
}

const RESERVED_HEADERS: &[&str] = &[
    "from",
    "to",
    "cc",
    "bcc",
    "subject",
    "date",
    "message-id",
    "mime-version",
    "content-type",
    "content-transfer-encoding",
    "dkim-signature",
    "return-path",
    "list-unsubscribe",
    "list-unsubscribe-post",
];

fn validate_headers(
    headers: serde_json::Map<String, serde_json::Value>,
) -> Result<serde_json::Map<String, serde_json::Value>> {
    for (name, value) in &headers {
        let valid_name = !name.is_empty() && name.chars().all(|c| c.is_ascii_graphic() && c != ':');
        if !valid_name || RESERVED_HEADERS.contains(&name.to_ascii_lowercase().as_str()) {
            return Err(CoreError::validation(format!(
                "header `{name}` is not allowed"
            )));
        }
        match value.as_str() {
            Some(v) if !v.chars().any(|c| c == '\r' || c == '\n') => {}
            _ => {
                return Err(CoreError::validation(format!(
                    "header `{name}` must be a single-line string"
                )))
            }
        }
    }
    Ok(headers)
}

fn validate_attachments(inputs: Vec<AttachmentInput>) -> Result<Vec<Attachment>> {
    let mut total = 0usize;
    let mut out = Vec::with_capacity(inputs.len());
    for a in inputs {
        let filename = a
            .filename
            .filter(|f| !f.trim().is_empty())
            .ok_or_else(|| CoreError::validation("Attachment must have a `filename`."))?;
        if a.path.is_some() && a.content.is_none() {
            return Err(CoreError::validation(
                "Attachment `path` is not supported; send base64 `content`.",
            ));
        }
        let content = a.content.ok_or_else(|| {
            CoreError::validation("Attachment must have either a `content` or `path`.")
        })?;
        let compact: String = content.chars().filter(|c| !c.is_whitespace()).collect();
        base64::engine::general_purpose::STANDARD
            .decode(&compact)
            .map_err(|_| {
                CoreError::validation(format!(
                    "Attachment `{filename}` content is not valid base64."
                ))
            })?;
        total += compact.len();
        if total > CoreConfig::MAX_ATTACHMENT_BYTES {
            return Err(CoreError::validation("Attachments exceed the 40MB limit."));
        }
        out.push(Attachment {
            filename,
            content: compact,
            content_type: a.content_type,
            cid: a.cid,
        });
    }
    Ok(out)
}
