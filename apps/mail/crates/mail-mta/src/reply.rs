//! SMTP reply parsing (RFC 5321 §4.2) with enhanced status codes (RFC 3463).

use std::fmt;
use std::time::Duration;

use mail_types::DeliveryOutcome;
use tokio::io::{AsyncBufRead, AsyncBufReadExt};

use crate::error::SmtpError;

/// Longest single reply line we accept (RFC 5321 §4.5.3.1.5 says 512; be lenient).
const MAX_LINE_BYTES: usize = 4096;
/// Most lines in one multi-line reply (EHLO can be long; 100 is generous).
const MAX_LINES: usize = 100;

/// One complete SMTP reply, possibly multi-line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub code: u16,
    /// Enhanced status code such as `5.1.1`, when present on the first line.
    pub enhanced: Option<String>,
    /// Text of each line, without the code and separator.
    pub lines: Vec<String>,
}

impl Reply {
    pub fn synthetic(code: u16, enhanced: Option<&str>, message: impl Into<String>) -> Self {
        Reply {
            code,
            enhanced: enhanced.map(str::to_owned),
            lines: vec![message.into()],
        }
    }

    pub fn message(&self) -> String {
        self.lines.join(" ")
    }

    pub fn is_positive(&self) -> bool {
        (200..300).contains(&self.code)
    }

    pub fn is_intermediate(&self) -> bool {
        (300..400).contains(&self.code)
    }

    pub fn is_transient(&self) -> bool {
        (400..500).contains(&self.code)
    }

    pub fn is_permanent(&self) -> bool {
        (500..600).contains(&self.code)
    }

    /// 2xx is delivered, 5xx bounces, everything else (4xx, odd codes) defers.
    pub fn outcome(&self) -> DeliveryOutcome {
        if self.is_positive() {
            DeliveryOutcome::Delivered
        } else if self.is_permanent() {
            DeliveryOutcome::Bounced
        } else {
            DeliveryOutcome::Deferred
        }
    }

    /// Keywords advertised in an EHLO reply (every line after the first).
    pub fn ehlo_keywords(&self) -> impl Iterator<Item = &str> {
        self.lines.iter().skip(1).map(|l| l.trim())
    }
}

impl fmt::Display for Reply {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.enhanced {
            Some(esc) => write!(f, "{} {} {}", self.code, esc, self.message()),
            None => write!(f, "{} {}", self.code, self.message()),
        }
    }
}

/// Parses one reply line into (code, is_last, text).
fn parse_line(line: &str) -> Result<(u16, bool, &str), SmtpError> {
    let bytes = line.as_bytes();
    if bytes.len() < 3 || !bytes[..3].iter().all(u8::is_ascii_digit) {
        return Err(SmtpError::Protocol(format!("malformed reply line: {line:?}")));
    }
    let code = line[..3]
        .parse::<u16>()
        .map_err(|_| SmtpError::Protocol(format!("bad reply code: {line:?}")))?;
    match bytes.get(3) {
        None => Ok((code, true, "")),
        Some(b' ') => Ok((code, true, &line[4..])),
        Some(b'-') => Ok((code, false, &line[4..])),
        Some(_) => Err(SmtpError::Protocol(format!(
            "bad separator in reply: {line:?}"
        ))),
    }
}

/// Extracts a leading enhanced status code (`c.s.d`) from reply text.
fn split_enhanced(code: u16, text: &str) -> (Option<String>, String) {
    let class = code / 100;
    let Some((first, rest)) = text.split_once(' ').or(Some((text, ""))) else {
        return (None, text.to_owned());
    };
    let parts: Vec<&str> = first.split('.').collect();
    let is_esc = parts.len() == 3
        && parts[0].len() == 1
        && parts[0].as_bytes()[0] == b'0' + class as u8
        && parts.iter().skip(1).all(|p| {
            !p.is_empty() && p.len() <= 3 && p.bytes().all(|b| b.is_ascii_digit())
        });
    if is_esc && (2..=5).contains(&class) {
        (Some(first.to_owned()), rest.to_owned())
    } else {
        (None, text.to_owned())
    }
}

/// Reads one full (possibly multi-line) reply within `timeout`.
pub async fn read_reply<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    timeout: Duration,
    phase: &'static str,
) -> Result<Reply, SmtpError> {
    tokio::time::timeout(timeout, read_reply_inner(reader))
        .await
        .map_err(|_| SmtpError::Timeout(phase))?
}

async fn read_reply_inner<R: AsyncBufRead + Unpin>(reader: &mut R) -> Result<Reply, SmtpError> {
    let mut lines = Vec::new();
    let mut code = 0u16;
    let mut enhanced = None;
    let mut buf = Vec::with_capacity(128);
    loop {
        buf.clear();
        let n = reader
            .read_until(b'\n', &mut buf)
            .await
            .map_err(|e| SmtpError::io("read reply", e))?;
        if n == 0 {
            return Err(SmtpError::Protocol("connection closed by peer".into()));
        }
        if buf.len() > MAX_LINE_BYTES {
            return Err(SmtpError::Protocol("reply line too long".into()));
        }
        let line = String::from_utf8_lossy(&buf);
        let line = line.trim_end_matches(['\r', '\n']);
        let (line_code, last, text) = parse_line(line)?;
        if lines.is_empty() {
            code = line_code;
            let (esc, rest) = split_enhanced(code, text);
            enhanced = esc;
            lines.push(rest);
        } else {
            if line_code != code {
                return Err(SmtpError::Protocol(format!(
                    "inconsistent multi-line reply codes {code} vs {line_code}"
                )));
            }
            lines.push(text.to_owned());
        }
        if last {
            break;
        }
        if lines.len() >= MAX_LINES {
            return Err(SmtpError::Protocol("multi-line reply too long".into()));
        }
    }
    Ok(Reply {
        code,
        enhanced,
        lines,
    })
}
