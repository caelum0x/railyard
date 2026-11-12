//! Redirect allow-listing. Origins match exactly (scheme + host + port);
//! there are no wildcards and no suffix matching.

use url::Url;

use crate::error::AuthError;

fn is_loopback(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "[::1]")
}

/// Parse an allow-list entry into its canonical origin, e.g.
/// `https://App.example.com:443/` → `https://app.example.com`.
/// Only `https` is accepted, except `http` on loopback for local development.
pub fn normalize_origin(raw: &str) -> Result<String, String> {
    let url = Url::parse(raw.trim()).map_err(|_| format!("{raw:?} is not a URL"))?;
    check_scheme_and_host(&url).map_err(|why| format!("{raw:?}: {why}"))?;
    let bare_path = url.path().is_empty() || url.path() == "/";
    if !bare_path || url.query().is_some() || url.fragment().is_some() {
        return Err(format!(
            "{raw:?} must be an origin only (no path, query or fragment)"
        ));
    }
    Ok(url.origin().ascii_serialization())
}

fn check_scheme_and_host(url: &Url) -> Result<(), &'static str> {
    let host = url.host_str().ok_or("missing host")?;
    match url.scheme() {
        "https" => {}
        "http" if is_loopback(host) => {}
        "http" => return Err("http is only allowed on localhost"),
        _ => return Err("scheme must be https"),
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("credentials in URL are not allowed");
    }
    Ok(())
}

/// Validate a `redirect_to` against the project's allow-list and return it
/// parsed. Any fragment the caller supplied is dropped; we set our own.
pub fn validate_redirect(redirect_to: &str, allowed: &[String]) -> Result<Url, AuthError> {
    let mut url = Url::parse(redirect_to.trim()).map_err(|_| {
        AuthError::bad_request("invalid_redirect", "redirect_to is not a valid URL")
    })?;
    check_scheme_and_host(&url)
        .map_err(|why| AuthError::bad_request("invalid_redirect", format!("redirect_to: {why}")))?;
    let origin = url.origin().ascii_serialization();
    if !allowed.iter().any(|a| a == &origin) {
        return Err(AuthError::bad_request(
            "redirect_not_allowed",
            "redirect_to is not on this project's allowed origins",
        ));
    }
    url.set_fragment(None);
    Ok(url)
}

/// Attach `key=value&...` as the URL fragment so the values never reach the
/// receiving server's access logs.
pub fn with_fragment(mut url: Url, pairs: &[(&str, &str)]) -> Url {
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in pairs {
        serializer.append_pair(k, v);
    }
    url.set_fragment(Some(&serializer.finish()));
    url
}
