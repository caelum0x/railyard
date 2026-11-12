//! Wire-level helpers: bounded line reading, DATA body collection with
//! dot-unstuffing, reply writing and the EHLO capability list.

use std::io;
use std::time::Duration;

use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};

use crate::config::SubmitConfig;
use crate::error::Reply;

/// RFC 5321 allows 512 octets for a command line; smtp-proto tolerates 4096.
pub const MAX_COMMAND_LINE: usize = 4096;
/// Lines inside DATA may be long (unwrapped HTML); cap them well above 998.
pub const MAX_DATA_LINE: usize = 1024 * 1024;

/// What `read_line` can come back with besides bytes.
#[derive(Debug)]
pub enum LineError {
    Eof,
    TooLong,
    Timeout,
    Io(io::Error),
}

impl From<io::Error> for LineError {
    fn from(e: io::Error) -> Self {
        LineError::Io(e)
    }
}

/// Read one LF-terminated line (CRLF kept) of at most `max` bytes.
pub async fn read_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    max: usize,
    timeout: Duration,
) -> Result<Vec<u8>, LineError> {
    let mut line = Vec::new();
    loop {
        let fut = reader.fill_buf();
        let buf = match tokio::time::timeout(timeout, fut).await {
            Ok(Ok(b)) => b,
            Ok(Err(e)) => return Err(LineError::Io(e)),
            Err(_) => return Err(LineError::Timeout),
        };
        if buf.is_empty() {
            return Err(LineError::Eof);
        }
        match buf.iter().position(|b| *b == b'\n') {
            Some(pos) => {
                let take = pos + 1;
                if line.len() + take > max {
                    reader.consume(take);
                    return Err(LineError::TooLong);
                }
                line.extend_from_slice(&buf[..take]);
                reader.consume(take);
                return Ok(line);
            }
            None => {
                let len = buf.len();
                if line.len() + len > max {
                    reader.consume(len);
                    drain_until_lf(reader, timeout).await?;
                    return Err(LineError::TooLong);
                }
                line.extend_from_slice(buf);
                reader.consume(len);
            }
        }
    }
}

/// Discard input up to and including the next LF (after an over-long line).
async fn drain_until_lf<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    timeout: Duration,
) -> Result<(), LineError> {
    loop {
        let buf = match tokio::time::timeout(timeout, reader.fill_buf()).await {
            Ok(Ok(b)) => b,
            Ok(Err(e)) => return Err(LineError::Io(e)),
            Err(_) => return Err(LineError::Timeout),
        };
        if buf.is_empty() {
            return Err(LineError::Eof);
        }
        match buf.iter().position(|b| *b == b'\n') {
            Some(pos) => {
                reader.consume(pos + 1);
                return Ok(());
            }
            None => {
                let len = buf.len();
                reader.consume(len);
            }
        }
    }
}

/// Result of collecting a DATA body.
pub enum DataBody {
    /// The complete message, dot-unstuffed, CRLF line endings.
    Complete(Vec<u8>),
    /// The client sent more than `max` bytes; everything up to the final
    /// `.` line has been consumed so the session can carry on.
    TooLarge,
}

/// Read the message body after `354`, up to the terminating `.` line.
pub async fn read_data<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    max: usize,
    timeout: Duration,
) -> Result<DataBody, LineError> {
    let mut body: Vec<u8> = Vec::new();
    let mut overflow = false;
    loop {
        let line = read_line(reader, MAX_DATA_LINE, timeout).await?;
        let trimmed = strip_eol(&line);
        if trimmed == b"." {
            break;
        }
        if overflow {
            continue;
        }
        let payload = if trimmed.first() == Some(&b'.') {
            &trimmed[1..]
        } else {
            trimmed
        };
        if body.len() + payload.len() + 2 > max {
            overflow = true;
            body.clear();
            continue;
        }
        body.extend_from_slice(payload);
        body.extend_from_slice(b"\r\n");
    }
    Ok(if overflow {
        DataBody::TooLarge
    } else {
        DataBody::Complete(body)
    })
}

/// Remove a trailing CRLF or LF.
pub fn strip_eol(line: &[u8]) -> &[u8] {
    let mut end = line.len();
    if end > 0 && line[end - 1] == b'\n' {
        end -= 1;
    }
    if end > 0 && line[end - 1] == b'\r' {
        end -= 1;
    }
    &line[..end]
}

/// Send one reply line and flush.
pub async fn send<W: AsyncWrite + Unpin>(io: &mut W, reply: &Reply) -> io::Result<()> {
    io.write_all(reply.line().as_bytes()).await?;
    io.flush().await
}

/// Send a raw, already CRLF-terminated multi-line response.
pub async fn send_raw<W: AsyncWrite + Unpin>(io: &mut W, text: &str) -> io::Result<()> {
    io.write_all(text.as_bytes()).await?;
    io.flush().await
}

/// The EHLO reply. AUTH is only advertised once TLS is up; STARTTLS only
/// while it is not.
pub fn ehlo_response(cfg: &SubmitConfig, tls_active: bool) -> String {
    let mut lines: Vec<String> = vec![
        format!("{} Hello", cfg.hostname),
        "PIPELINING".into(),
        format!("SIZE {}", cfg.max_message_bytes),
        "8BITMIME".into(),
        "SMTPUTF8".into(),
        "ENHANCEDSTATUSCODES".into(),
    ];
    if tls_active {
        lines.push("AUTH PLAIN LOGIN".into());
    } else {
        lines.push("STARTTLS".into());
    }
    lines.push("HELP".into());
    let last = lines.len() - 1;
    lines
        .iter()
        .enumerate()
        .map(|(i, l)| {
            if i == last {
                format!("250 {l}\r\n")
            } else {
                format!("250-{l}\r\n")
            }
        })
        .collect()
}
