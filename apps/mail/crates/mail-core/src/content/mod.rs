//! Content checks run on every send before it is queued: executable
//! attachments, obvious phishing patterns and a URL blocklist (Spamhaus DBL).
//! Test-mode sends are checked too; nothing here touches the database.

pub mod attachments;
pub mod dbl;
pub mod phishing;
pub mod urls;

use crate::address::Mailbox;
use crate::error::{CoreError, Result};
use crate::model::Attachment;

pub use dbl::DblChecker;

/// What the checks look at. For raw SMTP submissions `raw` carries the
/// finished message and `html`/`text` are empty.
pub struct ContentInput<'a> {
    pub from_header: &'a str,
    pub from_domain: &'a str,
    pub subject: &'a str,
    pub html: Option<&'a str>,
    pub text: Option<&'a str>,
    pub attachments: &'a [Attachment],
    pub raw: Option<&'a [u8]>,
    /// Domains verified on the account: trusted link targets.
    pub trusted_domains: &'a [String],
}

/// Strip tags so phrases split by markup still match.
fn strip_tags(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => {
                in_tag = false;
                out.push(' ');
            }
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    out
}

fn body_text(input: &ContentInput<'_>) -> String {
    let mut text = String::new();
    if let Some(t) = input.text {
        text.push_str(t);
        text.push('\n');
    }
    if let Some(h) = input.html {
        text.push_str(&strip_tags(h));
        text.push('\n');
    }
    if let Some(raw) = input.raw {
        text.push_str(&strip_tags(&String::from_utf8_lossy(raw)));
    }
    text
}

/// All link hosts in the message (raw html/text plus the stripped text).
fn link_hosts(input: &ContentInput<'_>) -> Vec<String> {
    let mut sources = String::new();
    if let Some(h) = input.html {
        sources.push_str(h);
        sources.push('\n');
    }
    if let Some(t) = input.text {
        sources.push_str(t);
        sources.push('\n');
    }
    if let Some(raw) = input.raw {
        sources.push_str(&String::from_utf8_lossy(raw));
    }
    urls::extract_hosts(&sources)
}

/// Run every content check. `dbl` is the optional URL blocklist.
pub async fn scan(input: &ContentInput<'_>, dbl: Option<&DblChecker>) -> Result<()> {
    attachments::check_attachments(input.attachments)?;
    if let Some(raw) = input.raw {
        attachments::check_raw_parts(raw)?;
    }
    let display_name = Mailbox::parse(input.from_header).ok().and_then(|m| m.name);
    let hosts = link_hosts(input);
    let text = body_text(input);
    phishing::check(&phishing::PhishingInput {
        from_display_name: display_name.as_deref(),
        from_domain: input.from_domain,
        subject: input.subject,
        body_text: &text,
        link_hosts: &hosts,
        trusted_domains: input.trusted_domains,
    })?;
    if let Some(dbl) = dbl {
        if let Some((host, code)) = dbl.first_listed(&hosts).await {
            return Err(CoreError::ContentBlocked(format!(
                "This message links to `{host}`, which is on the {} blocklist ({code}). Remove the link or contact support.",
                dbl.zone()
            )));
        }
    }
    Ok(())
}
