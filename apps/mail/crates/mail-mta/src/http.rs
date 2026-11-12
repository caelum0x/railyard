//! Minimal HTTPS GET over tokio-rustls, used only to fetch MTA-STS policy
//! files (RFC 8461 §3.3). No redirects are followed, by specification.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use rustls::pki_types::ServerName;
use rustls::ClientConfig;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

/// Bytes we are willing to read for one policy response.
const MAX_RESPONSE_BYTES: usize = 64 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum HttpError {
    #[error("connect: {0}")]
    Connect(String),
    #[error("tls: {0}")]
    Tls(String),
    #[error("timeout")]
    Timeout,
    #[error("i/o: {0}")]
    Io(#[from] std::io::Error),
    #[error("malformed response: {0}")]
    Malformed(String),
    #[error("http status {0}")]
    Status(u16),
    #[error("response too large")]
    TooLarge,
}

/// Fetches `https://{host}{path}` from `addrs` (tried in order), returning the body.
pub async fn https_get(
    tls: Arc<ClientConfig>,
    host: &str,
    addrs: &[SocketAddr],
    path: &str,
    timeout: Duration,
) -> Result<Vec<u8>, HttpError> {
    tokio::time::timeout(timeout, https_get_inner(tls, host, addrs, path))
        .await
        .map_err(|_| HttpError::Timeout)?
}

async fn https_get_inner(
    tls: Arc<ClientConfig>,
    host: &str,
    addrs: &[SocketAddr],
    path: &str,
) -> Result<Vec<u8>, HttpError> {
    let mut last = HttpError::Connect("no addresses".into());
    for addr in addrs {
        match TcpStream::connect(addr).await {
            Ok(stream) => return request(tls, host, stream, path).await,
            Err(e) => last = HttpError::Connect(format!("{addr}: {e}")),
        }
    }
    Err(last)
}

async fn request(
    tls: Arc<ClientConfig>,
    host: &str,
    stream: TcpStream,
    path: &str,
) -> Result<Vec<u8>, HttpError> {
    let name = ServerName::try_from(host.to_owned())
        .map_err(|e| HttpError::Tls(format!("invalid server name {host:?}: {e}")))?;
    let mut tls_stream = TlsConnector::from(tls)
        .connect(name, stream)
        .await
        .map_err(|e| HttpError::Tls(e.to_string()))?;
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: scribase-mail-mta/0.1\r\nAccept: text/plain\r\nConnection: close\r\n\r\n"
    );
    tls_stream.write_all(req.as_bytes()).await?;
    let mut raw = Vec::with_capacity(2048);
    let mut chunk = [0u8; 4096];
    loop {
        let n = match tls_stream.read(&mut chunk).await {
            Ok(0) => break,
            Ok(n) => n,
            // Servers that skip close_notify surface as UnexpectedEof; body is complete.
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(HttpError::Io(e)),
        };
        raw.extend_from_slice(&chunk[..n]);
        if raw.len() > MAX_RESPONSE_BYTES {
            return Err(HttpError::TooLarge);
        }
    }
    parse_response(&raw)
}

fn parse_response(raw: &[u8]) -> Result<Vec<u8>, HttpError> {
    let header_end = find(raw, b"\r\n\r\n")
        .ok_or_else(|| HttpError::Malformed("no header terminator".into()))?;
    let head = String::from_utf8_lossy(&raw[..header_end]);
    let body = &raw[header_end + 4..];
    let mut lines = head.lines();
    let status_line = lines
        .next()
        .ok_or_else(|| HttpError::Malformed("empty status line".into()))?;
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| HttpError::Malformed(format!("bad status line {status_line:?}")))?;
    if status != 200 {
        return Err(HttpError::Status(status));
    }
    let mut chunked = false;
    let mut content_length = None;
    for line in lines {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        match k.trim().to_ascii_lowercase().as_str() {
            "transfer-encoding" => chunked = v.trim().eq_ignore_ascii_case("chunked"),
            "content-length" => content_length = v.trim().parse::<usize>().ok(),
            _ => {}
        }
    }
    if chunked {
        return decode_chunked(body);
    }
    match content_length {
        Some(len) if len <= body.len() => Ok(body[..len].to_vec()),
        _ => Ok(body.to_vec()),
    }
}

fn decode_chunked(mut body: &[u8]) -> Result<Vec<u8>, HttpError> {
    let mut out = Vec::with_capacity(body.len());
    loop {
        let line_end = find(body, b"\r\n")
            .ok_or_else(|| HttpError::Malformed("truncated chunk size".into()))?;
        let size_str = String::from_utf8_lossy(&body[..line_end]);
        let size_str = size_str.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_str, 16)
            .map_err(|_| HttpError::Malformed(format!("bad chunk size {size_str:?}")))?;
        body = &body[line_end + 2..];
        if size == 0 {
            return Ok(out);
        }
        if body.len() < size + 2 {
            return Err(HttpError::Malformed("truncated chunk".into()));
        }
        out.extend_from_slice(&body[..size]);
        body = &body[size + 2..];
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}
