//! Parsing of RFC 822-style `Name: value` field blocks, as used by
//! `message/delivery-status` (RFC 3464) and `message/feedback-report`
//! (RFC 5965) bodies.

use mail_parser::{Message, MessagePart};

/// One group of fields (groups are separated by blank lines).
pub type FieldGroup = Vec<(String, String)>;

/// Splits text into groups of folded `Name: value` fields.
pub fn parse_groups(text: &str) -> Vec<FieldGroup> {
    let mut groups: Vec<FieldGroup> = Vec::new();
    let mut current: FieldGroup = Vec::new();
    for raw_line in text.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line.trim().is_empty() {
            if !current.is_empty() {
                groups.push(std::mem::take(&mut current));
            }
            continue;
        }
        if line.starts_with([' ', '\t']) {
            if let Some((_, value)) = current.last_mut() {
                value.push(' ');
                value.push_str(line.trim());
            }
            continue;
        }
        if let Some((name, value)) = line.split_once(':') {
            current.push((name.trim().to_lowercase(), value.trim().to_owned()));
        }
    }
    if !current.is_empty() {
        groups.push(current);
    }
    groups
}

/// Case-insensitive field lookup within a group.
pub fn get<'a>(group: &'a FieldGroup, name: &str) -> Option<&'a str> {
    let name = name.to_lowercase();
    group
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, v)| v.as_str())
}

/// Strips a `type; ` prefix such as `rfc822; user@example.com` or
/// `smtp; 550 5.1.1 ...`, returning the payload.
pub fn typed_value(value: &str) -> &str {
    match value.split_once(';') {
        Some((_, rest)) => rest.trim(),
        None => value.trim(),
    }
}

/// Removes surrounding angle brackets from an address.
pub fn unbracket(addr: &str) -> &str {
    addr.trim().trim_start_matches('<').trim_end_matches('>').trim()
}

/// Finds the first part with the given `type/subtype`.
pub fn find_part<'m>(message: &'m Message<'m>, ctype: &str, subtype: &str) -> Option<MessagePart<'m>> {
    message
        .parts()
        .find(|p| p.is_content_type(ctype, subtype))
}

/// Decoded body of a part as text (lossy for non-UTF-8).
pub fn part_text(part: &MessagePart<'_>) -> String {
    match part.text() {
        Some(t) => t.into_owned(),
        None => String::from_utf8_lossy(&part.decoded()).into_owned(),
    }
}

/// Extracts the VERP id from `bounces+<id>@domain`-style addresses.
pub fn verp_id<'a>(addr: &'a str, prefix: &str) -> Option<&'a str> {
    let addr = unbracket(addr);
    let (local, _) = addr.rsplit_once('@')?;
    let needle = format!("{prefix}+");
    if local.len() > needle.len() && local[..needle.len()].eq_ignore_ascii_case(&needle) {
        Some(&local[needle.len()..])
    } else {
        None
    }
}
