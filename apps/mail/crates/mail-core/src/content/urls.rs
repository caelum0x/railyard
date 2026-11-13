//! Link extraction from message bodies and the small domain helpers the
//! content checks share.

/// Hosts (lowercased, no port) of every `http(s)://` URL in `text`. Hosts
/// written with a userinfo trick (`https://paypal.com@evil.example/`) resolve
/// to the real host after the `@`, which is exactly what a browser would do.
pub fn extract_hosts(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let lower = text.to_ascii_lowercase();
    let mut rest = lower.as_str();
    while let Some(pos) = rest.find("http") {
        rest = &rest[pos..];
        let after = rest
            .strip_prefix("https://")
            .or_else(|| rest.strip_prefix("http://"));
        let Some(after) = after else {
            rest = &rest[4..];
            continue;
        };
        let end = after
            .find(|c: char| {
                matches!(c, '/' | '?' | '#' | '"' | '\'' | '<' | '>' | ')' | ']')
                    || c.is_whitespace()
                    || c == '&'
                    || c == ';'
            })
            .unwrap_or(after.len());
        let authority = &after[..end];
        let host = authority
            .rsplit_once('@')
            .map(|(_, h)| h)
            .unwrap_or(authority);
        let host = strip_port(host).trim_end_matches('.');
        if !host.is_empty() && !out.iter().any(|h| h == host) {
            out.push(host.to_string());
        }
        rest = &after[end..];
    }
    out
}

fn strip_port(host: &str) -> &str {
    if host.starts_with('[') {
        return host;
    }
    host.rsplit_once(':')
        .filter(|(_, p)| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
        .map(|(h, _)| h)
        .unwrap_or(host)
}

/// The registrable part of a host: the last two labels, or three when the
/// second-level label is a common public suffix like `co.uk`.
pub fn registrable(host: &str) -> String {
    let labels: Vec<&str> = host.trim_end_matches('.').split('.').collect();
    if labels.len() <= 2 {
        return host.to_ascii_lowercase();
    }
    let second = labels[labels.len() - 2];
    let take = if matches!(
        second,
        "co" | "com" | "org" | "net" | "gov" | "edu" | "ac" | "or" | "ne" | "go"
    ) && labels[labels.len() - 1].len() == 2
    {
        3
    } else {
        2
    };
    labels[labels.len() - take..].join(".").to_ascii_lowercase()
}

/// `true` when `host` is `domain` or a subdomain of it.
pub fn is_under(host: &str, domain: &str) -> bool {
    let (h, d) = (host.to_ascii_lowercase(), domain.to_ascii_lowercase());
    h == d || h.ends_with(&format!(".{d}"))
}

/// IPv4 / bracketed IPv6 literal used as a host.
pub fn is_ip_literal(host: &str) -> bool {
    host.starts_with('[')
        || (!host.is_empty()
            && host.split('.').count() == 4
            && host
                .split('.')
                .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_hosts_and_resolves_userinfo_trick() {
        let hosts = extract_hosts(
            "see <a href=\"https://App.Example.com:443/x?y=1\">x</a> and http://paypal.com@evil.test/login plus https://1.2.3.4/p",
        );
        assert_eq!(hosts, vec!["app.example.com", "evil.test", "1.2.3.4"]);
        assert!(is_ip_literal("1.2.3.4"));
    }

    #[test]
    fn registrable_handles_cc_slds() {
        assert_eq!(registrable("mail.example.co.uk"), "example.co.uk");
        assert_eq!(registrable("a.b.example.com"), "example.com");
        assert!(is_under("app.acme.io", "acme.io"));
        assert!(!is_under("notacme.io", "acme.io"));
    }
}
