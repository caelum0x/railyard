//! Obvious-phishing patterns: brand impersonation in the display name,
//! lookalike domains (of the big brands and of the sender's own domain) and
//! credential-harvest wording that links away from the sender's domains.

use super::urls::{is_ip_literal, is_under, registrable};
use crate::error::{CoreError, Result};

/// Brands most often impersonated, with the domains they really send from.
pub const BRANDS: &[(&str, &[&str])] = &[
    ("paypal", &["paypal.com"]),
    (
        "microsoft",
        &[
            "microsoft.com",
            "live.com",
            "outlook.com",
            "office.com",
            "microsoftonline.com",
        ],
    ),
    ("apple", &["apple.com", "icloud.com"]),
    ("google", &["google.com", "gmail.com", "googlemail.com"]),
    (
        "amazon",
        &["amazon.com", "amazon.co.uk", "amazon.de", "amazonaws.com"],
    ),
    ("netflix", &["netflix.com"]),
    (
        "facebook",
        &["facebook.com", "facebookmail.com", "meta.com"],
    ),
    ("instagram", &["instagram.com"]),
    ("whatsapp", &["whatsapp.com"]),
    ("linkedin", &["linkedin.com"]),
    ("dropbox", &["dropbox.com"]),
    ("docusign", &["docusign.com", "docusign.net"]),
    ("coinbase", &["coinbase.com"]),
    ("binance", &["binance.com"]),
    ("chase", &["chase.com", "jpmorgan.com"]),
    ("wellsfargo", &["wellsfargo.com"]),
    ("bankofamerica", &["bankofamerica.com"]),
    ("citibank", &["citi.com", "citibank.com"]),
    ("dhl", &["dhl.com", "dhl.de"]),
    ("fedex", &["fedex.com"]),
    ("usps", &["usps.com"]),
    ("irs", &["irs.gov"]),
];

/// Phrases that mark a credential-harvest attempt. Two or more of them plus
/// a link off the sender's domains is blocked.
pub const HARVEST_PHRASES: &[&str] = &[
    "verify your account",
    "verify your identity",
    "confirm your identity",
    "confirm your password",
    "confirm your account",
    "your account has been suspended",
    "your account has been locked",
    "your account will be closed",
    "your account will be suspended",
    "unusual sign-in",
    "unusual login",
    "suspicious activity",
    "update your payment information",
    "update your billing information",
    "your password will expire",
    "your password has expired",
    "re-enter your password",
    "validate your account",
    "security alert",
    "login to your account",
    "sign in to your account",
    "click here to verify",
    "failure to verify",
    "within 24 hours or",
];

/// Collapse a label to defeat the usual homoglyph swaps.
fn fold(label: &str) -> String {
    let mut s = String::with_capacity(label.len());
    for c in label.chars() {
        match c {
            '0' => s.push('o'),
            '1' | 'l' | 'i' | '|' | '!' => s.push('l'),
            '3' => s.push('e'),
            '4' => s.push('a'),
            '5' => s.push('s'),
            '7' => s.push('t'),
            '8' => s.push('b'),
            '9' | 'q' => s.push('g'),
            '-' | '_' | '.' => {}
            c => s.push(c.to_ascii_lowercase()),
        }
    }
    s.replace("rn", "m").replace("vv", "w").replace("cl", "d")
}

fn edit_distance_le_1(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.len().abs_diff(b.len()) > 1 {
        return false;
    }
    let (mut i, mut j, mut edits) = (0, 0, 0);
    while i < a.len() && j < b.len() {
        if a[i] == b[j] {
            i += 1;
            j += 1;
            continue;
        }
        edits += 1;
        if edits > 1 {
            return false;
        }
        match a.len().cmp(&b.len()) {
            std::cmp::Ordering::Greater => i += 1,
            std::cmp::Ordering::Less => j += 1,
            std::cmp::Ordering::Equal => {
                i += 1;
                j += 1;
            }
        }
    }
    edits + (a.len() - i) + (b.len() - j) <= 1
}

/// The second-level label of a registrable domain (`paypal` of `paypal.com`).
fn sld(domain: &str) -> &str {
    domain.split('.').next().unwrap_or(domain)
}

/// `candidate` imitates `genuine` when it is not the same domain but folds to
/// it, or is one edit away on a label of five or more characters.
pub fn is_lookalike(candidate: &str, genuine: &str) -> bool {
    let (c, g) = (registrable(candidate), registrable(genuine));
    if c == g || is_under(candidate, genuine) {
        return false;
    }
    let (cs, gs) = (sld(&c), sld(&g));
    if cs == gs {
        // Same brand label under another TLD (paypal.support): lookalike.
        return true;
    }
    fold(cs) == fold(gs) || (gs.len() >= 5 && edit_distance_le_1(cs, gs))
}

fn alnum(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_lowercase()
}

/// Everything the phishing rules look at.
pub struct PhishingInput<'a> {
    pub from_display_name: Option<&'a str>,
    pub from_domain: &'a str,
    pub subject: &'a str,
    pub body_text: &'a str,
    /// Hosts of every link in the message.
    pub link_hosts: &'a [String],
    /// Domains the sender legitimately controls (verified on the account).
    pub trusted_domains: &'a [String],
}

fn blocked(why: impl Into<String>) -> CoreError {
    CoreError::ContentBlocked(format!(
        "This message was refused by the content filter: {}.",
        why.into()
    ))
}

/// Rule A: a brand in the display name while sending from elsewhere.
fn check_display_name(input: &PhishingInput<'_>) -> Result<()> {
    let Some(name) = input.from_display_name else {
        return Ok(());
    };
    let folded = alnum(name);
    for (brand, domains) in BRANDS {
        if folded.contains(brand) && !domains.iter().any(|d| is_under(input.from_domain, d)) {
            return Err(blocked(format!(
                "the sender name impersonates {brand} but the message is sent from {}",
                input.from_domain
            )));
        }
    }
    Ok(())
}

/// Rule B: lookalike domains among the sender and the links.
fn check_lookalikes(input: &PhishingInput<'_>) -> Result<()> {
    let hosts =
        std::iter::once(input.from_domain.to_string()).chain(input.link_hosts.iter().cloned());
    for host in hosts {
        if is_ip_literal(&host) {
            continue;
        }
        for (brand, domains) in BRANDS {
            if domains.iter().any(|d| is_lookalike(&host, d)) {
                return Err(blocked(format!("`{host}` looks like {brand}'s domain")));
            }
        }
        if host != input.from_domain && is_lookalike(&host, input.from_domain) {
            return Err(blocked(format!(
                "the link to `{host}` imitates the sending domain {}",
                input.from_domain
            )));
        }
    }
    Ok(())
}

/// Rule C: harvest wording plus a link away from the sender's domains, or a
/// link to a bare IP address.
fn check_harvest(input: &PhishingInput<'_>) -> Result<()> {
    let text = format!("{}\n{}", input.subject, input.body_text).to_ascii_lowercase();
    let hits = HARVEST_PHRASES
        .iter()
        .filter(|p| text.contains(**p))
        .count();
    let brand_in_text = BRANDS
        .iter()
        .filter(|(brand, domains)| {
            text.contains(brand) && !domains.iter().any(|d| is_under(input.from_domain, d))
        })
        .map(|(brand, _)| *brand)
        .next();
    let foreign_link = input.link_hosts.iter().find(|h| {
        !is_under(h, input.from_domain)
            && registrable(h) != registrable(input.from_domain)
            && !input.trusted_domains.iter().any(|d| is_under(h, d))
    });
    if let Some(ip) = input.link_hosts.iter().find(|h| is_ip_literal(h)) {
        if hits >= 1 {
            return Err(blocked(format!(
                "account-verification wording with a link to a bare IP address ({ip})"
            )));
        }
    }
    match (hits, foreign_link, brand_in_text) {
        (h, Some(link), _) if h >= 2 => Err(blocked(format!(
            "account-verification wording with a link to `{link}`, which is not one of the sender's domains"
        ))),
        (h, Some(link), Some(brand)) if h >= 1 => Err(blocked(format!(
            "a {brand} account-verification message linking to `{link}`, sent from {}",
            input.from_domain
        ))),
        _ => Ok(()),
    }
}

/// Run every phishing rule.
pub fn check(input: &PhishingInput<'_>) -> Result<()> {
    check_display_name(input)?;
    check_lookalikes(input)?;
    check_harvest(input)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input<'a>(
        name: Option<&'a str>,
        from: &'a str,
        subject: &'a str,
        body: &'a str,
        links: &'a [String],
    ) -> PhishingInput<'a> {
        PhishingInput {
            from_display_name: name,
            from_domain: from,
            subject,
            body_text: body,
            link_hosts: links,
            trusted_domains: &[],
        }
    }

    #[test]
    fn lookalikes() {
        assert!(is_lookalike("paypa1.com", "paypal.com"));
        assert!(is_lookalike("rnicrosoft.com", "microsoft.com"));
        assert!(is_lookalike("paypal.support", "paypal.com"));
        assert!(!is_lookalike("mail.paypal.com", "paypal.com"));
        assert!(!is_lookalike("acme.io", "paypal.com"));
    }

    #[test]
    fn impersonation_and_harvest_block_but_normal_mail_passes() {
        let links = vec!["evil.example".to_string()];
        assert!(check(&input(Some("PayPal Support"), "acme.io", "hi", "hi", &[])).is_err());
        assert!(check(&input(
            None,
            "acme.io",
            "Security alert",
            "Unusual sign-in detected. Verify your account now.",
            &links
        ))
        .is_err());
        let own = vec!["app.acme.io".to_string()];
        assert!(check(&input(
            Some("Acme"),
            "acme.io",
            "Verify your account",
            "Click to verify your account",
            &own
        ))
        .is_ok());
        assert!(check(&input(
            Some("Acme"),
            "acme.io",
            "Your receipt",
            "Thanks!",
            &links
        ))
        .is_ok());
    }
}
