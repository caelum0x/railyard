//! `rit login`: one-command, no-form authentication against a rithub (Gitea)
//! server.
//!
//! Flow: PKCE (RFC 7636) authorization-code grant against Gitea's own OAuth2
//! provider, using a first-party public client ("Rit CLI") already registered
//! on rithub.dev. A loopback HTTP listener on `127.0.0.1:42813` receives the
//! redirect; the user never pastes a token. The resulting access/refresh
//! token pair is cached at `~/.config/rit/credentials.json` (mode 0600) and
//! used automatically by every other `rit` command that talks to a forge
//! (`push`, `fetch`, `pull`, `clone`, `issue`, `pr`, `import github`) once
//! `RIT_USERNAME`/`RIT_TOKEN` and URL userinfo are both absent — no env vars,
//! no re-login per command.
//!
//! The client id below is public by design (same model as `gh`'s own OAuth
//! app, or any native-app PKCE client): it identifies the application, not a
//! secret. No client secret is used or stored; PKCE is the whole security
//! boundary for this public client.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};

/// Public PKCE client registered on rithub.dev as "Rit CLI"
/// (`id=5`, `confidential_client=false`, redirect `http://127.0.0.1:42813/callback`).
const RIT_CLI_CLIENT_ID: &str = "a7e89e94-f193-4c2a-b24c-3f5322e639b0";
const LOOPBACK_PORT: u16 = 42813;
const DEFAULT_HOST: &str = "rithub.dev";
const SCOPES: &str = "read:user,write:repository,write:issue,write:organization,read:misc";

fn credentials_path() -> Result<PathBuf> {
    let home = std::env::var("HOME").context("HOME is not set")?;
    Ok(PathBuf::from(home)
        .join(".config")
        .join("rit")
        .join("credentials.json"))
}

#[derive(Debug, Clone)]
struct StoredCredential {
    username: String,
    access_token: String,
    refresh_token: String,
    expires_at: u64,
}

fn load_all() -> BTreeMap<String, StoredCredential> {
    let path = match credentials_path() {
        Ok(p) => p,
        Err(_) => return BTreeMap::new(),
    };
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return BTreeMap::new();
    };
    let Ok(parsed) = serde_json::from_str::<Value>(&raw) else {
        return BTreeMap::new();
    };
    let mut out = BTreeMap::new();
    if let Value::Object(map) = parsed {
        for (host, v) in map {
            let (Some(username), Some(access_token), Some(refresh_token), Some(expires_at)) = (
                v.get("username").and_then(Value::as_str),
                v.get("access_token").and_then(Value::as_str),
                v.get("refresh_token").and_then(Value::as_str),
                v.get("expires_at").and_then(Value::as_u64),
            ) else {
                continue;
            };
            out.insert(
                host,
                StoredCredential {
                    username: username.to_string(),
                    access_token: access_token.to_string(),
                    refresh_token: refresh_token.to_string(),
                    expires_at,
                },
            );
        }
    }
    out
}

fn save_all(all: &BTreeMap<String, StoredCredential>) -> Result<()> {
    let path = credentials_path()?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    let mut obj = serde_json::Map::new();
    for (host, cred) in all {
        obj.insert(
            host.clone(),
            json!({
                "username": cred.username,
                "access_token": cred.access_token,
                "refresh_token": cred.refresh_token,
                "expires_at": cred.expires_at,
            }),
        );
    }
    std::fs::write(&path, serde_json::to_vec_pretty(&Value::Object(obj))?)
        .with_context(|| format!("writing {}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Random URL-safe base64 string, `len` raw bytes of entropy.
fn random_urlsafe(len: usize) -> String {
    let mut buf = vec![0u8; len];
    // No external RNG dependency: /dev/urandom on unix, falling back to a
    // time+pid mix (login is a one-shot interactive command, not a place
    // that needs a CSPRNG dependency for a state/PKCE nonce).
    if std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut buf))
        .is_err()
    {
        let seed = now_unix()
            .wrapping_mul(2654435761)
            .wrapping_add(std::process::id() as u64);
        for (i, b) in buf.iter_mut().enumerate() {
            *b = ((seed >> ((i % 8) * 8)) & 0xff) as u8 ^ (i as u8);
        }
    }
    base64_url_no_pad(&buf)
}

fn base64_url_no_pad(bytes: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity((bytes.len() * 4).div_ceil(3));
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[((n >> 18) & 63) as usize] as char);
        out.push(ALPHABET[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[((n >> 6) & 63) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[(n & 63) as usize] as char);
        }
    }
    out
}

fn sha256(data: &[u8]) -> [u8; 32] {
    // Minimal, dependency-free SHA-256 (PKCE S256 challenge only).
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for block in msg.chunks(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

/// One JSON POST/GET through the system `curl` (same transport convention as
/// [`crate::remote`]): no secrets on the process argv, config fed on stdin
/// via `-K -`. A JSON body, when present, goes through a private temp file
/// referenced by the config (`-K` config directives can't embed a multi-line
/// JSON body inline portably across curl versions).
fn curl_json(
    method: &str,
    url: &str,
    bearer: Option<&str>,
    body: Option<&Value>,
) -> Result<(u16, Value)> {
    let body_file = body
        .map(|b| -> Result<PathBuf> {
            let tmp = std::env::temp_dir().join(format!(
                "rit-login-body-{}-{}.json",
                std::process::id(),
                now_unix()
            ));
            std::fs::write(&tmp, serde_json::to_vec(b)?)?;
            Ok(tmp)
        })
        .transpose()?;

    let mut config = format!(
        "url = \"{url}\"\nsilent\nshow-error\nwrite-out = \"\\n%{{http_code}}\"\nrequest = \"{method}\"\nheader = \"Content-Type: application/json\"\n"
    );
    if let Some(token) = bearer {
        config.push_str(&format!("header = \"Authorization: Bearer {token}\"\n"));
    }
    if let Some(path) = &body_file {
        config.push_str(&format!("data-binary = @{}\n", path.display()));
    }

    let mut cmd = Command::new("curl");
    cmd.arg("-K")
        .arg("-")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped());
    let mut child = cmd
        .spawn()
        .context("running curl (install curl to use `rit login`)")?;
    child
        .stdin
        .take()
        .ok_or_else(|| anyhow!("curl stdin unavailable"))?
        .write_all(config.as_bytes())?;
    let output = child.wait_with_output()?;
    if let Some(path) = &body_file {
        let _ = std::fs::remove_file(path);
    }
    parse_curl_output(output.stdout)
}

fn parse_curl_output(stdout: Vec<u8>) -> Result<(u16, Value)> {
    let text = String::from_utf8_lossy(&stdout);
    let (body, code) = text.rsplit_once('\n').unwrap_or(("", &text));
    let status: u16 = code.trim().parse().unwrap_or(0);
    let parsed = serde_json::from_str(body).unwrap_or(Value::Null);
    Ok((status, parsed))
}

/// Mint a fresh access token for `host` from a stored refresh token, saving
/// the rotated pair back to disk. Fully silent — no prompts.
fn refresh(host: &str, cred: &StoredCredential) -> Result<StoredCredential> {
    let (status, body) = curl_json(
        "POST",
        &format!("https://{host}/login/oauth/access_token"),
        None,
        Some(&json!({
            "client_id": RIT_CLI_CLIENT_ID,
            "grant_type": "refresh_token",
            "refresh_token": cred.refresh_token,
        })),
    )?;
    if status != 200 {
        bail!("refreshing rithub login for {host} failed (HTTP {status}); run `rit login` again");
    }
    let access_token = body
        .get("access_token")
        .and_then(Value::as_str)
        .context("no access_token in refresh response")?;
    let refresh_token = body
        .get("refresh_token")
        .and_then(Value::as_str)
        .unwrap_or(&cred.refresh_token);
    let expires_in = body
        .get("expires_in")
        .and_then(Value::as_u64)
        .unwrap_or(3600);
    let updated = StoredCredential {
        username: cred.username.clone(),
        access_token: access_token.to_string(),
        refresh_token: refresh_token.to_string(),
        expires_at: now_unix() + expires_in,
    };
    let mut all = load_all();
    all.insert(host.to_string(), updated.clone());
    save_all(&all)?;
    Ok(updated)
}

/// Resolve a usable `(username, token)` pair for `host` from `rit login`'s
/// cache, transparently refreshing an expired access token. Returns `None`
/// if the user has never logged in to this host.
pub fn stored_credential(host: &str) -> Option<(String, String)> {
    let all = load_all();
    let cred = all.get(host)?.clone();
    if cred.expires_at > now_unix() + 60 {
        return Some((cred.username, cred.access_token));
    }
    match refresh(host, &cred) {
        Ok(fresh) => Some((fresh.username, fresh.access_token)),
        Err(_) => Some((cred.username, cred.access_token)), // let the caller's own 401 handling report it
    }
}

/// `rit login [--host <rithub-host>]`: PKCE browser login, no token paste.
pub fn cmd_login(host: Option<&str>) -> Result<()> {
    let host = host
        .unwrap_or(DEFAULT_HOST)
        .trim_end_matches('/')
        .to_string();
    let host = host.strip_prefix("https://").unwrap_or(&host).to_string();

    let verifier = random_urlsafe(48);
    let challenge = base64_url_no_pad(&sha256(verifier.as_bytes()));
    let state = random_urlsafe(24);

    let listener = TcpListener::bind(("127.0.0.1", LOOPBACK_PORT)).with_context(|| {
        format!(
            "binding 127.0.0.1:{LOOPBACK_PORT} for the login callback (is another `rit login` already running?)"
        )
    })?;

    let redirect_uri = format!("http://127.0.0.1:{LOOPBACK_PORT}/callback");
    let authorize_url = format!(
        "https://{host}/login/oauth/authorize?client_id={RIT_CLI_CLIENT_ID}&redirect_uri={}&response_type=code&state={state}&code_challenge={challenge}&code_challenge_method=S256&scope={}",
        urlencode(&redirect_uri),
        urlencode(SCOPES),
    );

    println!("Opening your browser to sign in to {host} ...");
    println!("If it doesn't open, visit:\n  {authorize_url}\n");
    let _ = open_browser(&authorize_url);

    let (code, returned_state) = accept_callback(&listener)?;
    if returned_state != state {
        bail!("login callback state mismatch — possible interference, please retry `rit login`");
    }

    let (status, body) = curl_json(
        "POST",
        &format!("https://{host}/login/oauth/access_token"),
        None,
        Some(&json!({
            "client_id": RIT_CLI_CLIENT_ID,
            "redirect_uri": redirect_uri,
            "grant_type": "authorization_code",
            "code": code,
            "code_verifier": verifier,
        })),
    )?;
    if status != 200 {
        bail!("rithub login failed (HTTP {status}): {body}");
    }
    let access_token = body
        .get("access_token")
        .and_then(Value::as_str)
        .context("no access_token in response")?;
    let refresh_token = body
        .get("refresh_token")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let expires_in = body
        .get("expires_in")
        .and_then(Value::as_u64)
        .unwrap_or(3600);

    let (_, who) = curl_json(
        "GET",
        &format!("https://{host}/api/v1/user"),
        Some(access_token),
        None,
    )?;
    let username = who
        .get("login")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if username.is_empty() {
        bail!("logged in, but could not read the rithub username back from /api/v1/user");
    }

    let mut all = load_all();
    all.insert(
        host.clone(),
        StoredCredential {
            username: username.clone(),
            access_token: access_token.to_string(),
            refresh_token,
            expires_at: now_unix() + expires_in,
        },
    );
    save_all(&all)?;

    println!("Logged in to {host} as {username}. `rit push`/`rit import github`/`rit issue`/`rit pr` will use this automatically.");
    Ok(())
}

fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn open_browser(url: &str) -> Result<()> {
    #[cfg(target_os = "macos")]
    let opener = "open";
    #[cfg(target_os = "linux")]
    let opener = "xdg-open";
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let opener = "start";
    Command::new(opener).arg(url).spawn()?;
    Ok(())
}

/// Accept exactly one loopback HTTP GET for `/callback?code=...&state=...`,
/// reply with a small HTML page, then stop listening.
fn accept_callback(listener: &TcpListener) -> Result<(String, String)> {
    listener.set_nonblocking(false)?;
    loop {
        let (mut stream, _) = listener.accept().context("accepting the login callback")?;
        stream.set_read_timeout(Some(Duration::from_secs(120)))?;
        let mut buf = [0u8; 8192];
        let n = stream.read(&mut buf).unwrap_or(0);
        let request = String::from_utf8_lossy(&buf[..n]);
        let Some(first_line) = request.lines().next() else {
            continue;
        };
        let Some(path) = first_line.split_whitespace().nth(1) else {
            continue;
        };
        if !path.starts_with("/callback") {
            respond(&mut stream, "Not found.");
            continue;
        }
        let query = path.split_once('?').map(|(_, q)| q).unwrap_or("");
        let params = parse_query(query);
        if let Some(err) = params.get("error") {
            respond(
                &mut stream,
                "Login was not completed; you can close this window.",
            );
            bail!("rithub login denied: {err}");
        }
        let (Some(code), Some(state)) = (params.get("code"), params.get("state")) else {
            respond(
                &mut stream,
                "Missing code/state; you can close this window.",
            );
            continue;
        };
        respond(
            &mut stream,
            "Signed in to Rithub. You can close this window and return to your terminal.",
        );
        return Ok((code.clone(), state.clone()));
    }
}

fn respond(stream: &mut TcpStream, message: &str) {
    let body = format!("<html><body style=\"font-family:-apple-system,sans-serif;padding:3rem\">{message}</body></html>");
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes());
}

fn parse_query(query: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for pair in query.split('&') {
        let Some((k, v)) = pair.split_once('=') else {
            continue;
        };
        out.insert(url_decode(k), url_decode(v));
    }
    out
}

fn url_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                if let Ok(h) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                    out.push(h);
                    i += 3;
                    continue;
                }
                out.push(bytes[i]);
                i += 1;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}
