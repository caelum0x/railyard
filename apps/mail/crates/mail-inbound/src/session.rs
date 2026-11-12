//! One SMTP server session (RFC 5321 state machine with STARTTLS).

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use smtp_proto::request::receiver::DataReceiver;
use smtp_proto::{Error as ParseError, Request};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};

use crate::error::InboundError;
use crate::process::{AcceptedRcpt, Transaction};
use crate::route::{self, Route};
use crate::server::Shared;

pub trait AsyncStream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> AsyncStream for T {}
pub type BoxStream = Box<dyn AsyncStream>;

const MAX_LINE: usize = 8192;

enum Flow {
    Continue,
    Close,
}

pub(crate) struct Session {
    shared: Arc<Shared>,
    io: BufReader<BoxStream>,
    remote: SocketAddr,
    tls: bool,
    helo: Option<String>,
    mail_from: Option<String>,
    rcpts: Vec<AcceptedRcpt>,
    errors: u32,
}

impl Session {
    pub(crate) fn new(shared: Arc<Shared>, stream: BoxStream, remote: SocketAddr) -> Self {
        Session {
            shared,
            io: BufReader::new(stream),
            remote,
            tls: false,
            helo: None,
            mail_from: None,
            rcpts: Vec::new(),
            errors: 0,
        }
    }

    async fn reply(&mut self, text: &str) -> Result<(), InboundError> {
        tracing::trace!(peer = %self.remote, "<< {}", text.trim_end());
        self.io.get_mut().write_all(text.as_bytes()).await?;
        self.io.get_mut().flush().await?;
        Ok(())
    }

    /// Replies and counts the error; closes after too many.
    async fn fail(&mut self, text: &str) -> Result<Flow, InboundError> {
        self.errors += 1;
        if self.errors > self.shared.cfg.max_errors {
            self.reply("421 4.7.0 Too many errors, closing connection\r\n").await?;
            return Ok(Flow::Close);
        }
        self.reply(text).await?;
        Ok(Flow::Continue)
    }

    fn reset(&mut self) {
        self.mail_from = None;
        self.rcpts.clear();
    }

    async fn read_line(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>, InboundError> {
        let mut line = Vec::with_capacity(256);
        let n = tokio::time::timeout(timeout, self.io.read_until(b'\n', &mut line))
            .await
            .map_err(|_| InboundError::Io(std::io::Error::new(std::io::ErrorKind::TimedOut, "command timeout")))??;
        Ok((n > 0).then_some(line))
    }

    pub(crate) async fn run(mut self) -> Result<(), InboundError> {
        let banner = format!("220 {} ESMTP Scribase Mail\r\n", self.shared.cfg.hostname);
        self.reply(&banner).await?;
        loop {
            let line = match self.read_line(self.shared.cfg.command_timeout).await {
                Ok(Some(l)) => l,
                Ok(None) => return Ok(()),
                Err(InboundError::Io(e)) if e.kind() == std::io::ErrorKind::TimedOut => {
                    let _ = self.reply("421 4.4.2 Idle timeout, closing connection\r\n").await;
                    return Ok(());
                }
                Err(e) => return Err(e),
            };
            if line.len() > MAX_LINE {
                if let Flow::Close = self.fail("500 5.5.2 Line too long\r\n").await? {
                    return Ok(());
                }
                continue;
            }
            tracing::trace!(peer = %self.remote, ">> {}", String::from_utf8_lossy(&line).trim_end());
            let request = Request::parse(&mut line.iter());
            let flow = match request {
                Ok(req) => self.dispatch(req.into_owned()).await?,
                Err(e) => self.fail(parse_error_reply(&e)).await?,
            };
            if let Flow::Close = flow {
                return Ok(());
            }
        }
    }

    async fn dispatch(&mut self, req: Request<String>) -> Result<Flow, InboundError> {
        match req {
            Request::Ehlo { host } => {
                self.helo = Some(host.clone());
                self.reset();
                let cfg = &self.shared.cfg;
                let mut out = format!(
                    "250-{} greets {}\r\n250-PIPELINING\r\n250-SIZE {}\r\n250-8BITMIME\r\n250-SMTPUTF8\r\n250-ENHANCEDSTATUSCODES\r\n",
                    cfg.hostname, host, cfg.max_message_size
                );
                if self.shared.tls.is_some() && !self.tls {
                    out.push_str("250-STARTTLS\r\n");
                }
                out.push_str("250 HELP\r\n");
                self.reply(&out).await?;
                Ok(Flow::Continue)
            }
            Request::Helo { host } => {
                self.helo = Some(host);
                self.reset();
                let text = format!("250 {}\r\n", self.shared.cfg.hostname);
                self.reply(&text).await?;
                Ok(Flow::Continue)
            }
            Request::StartTls => self.start_tls().await,
            Request::Mail { from } => {
                if self.helo.is_none() {
                    return self.fail("503 5.5.1 Send HELO/EHLO first\r\n").await;
                }
                if self.mail_from.is_some() {
                    return self.fail("503 5.5.1 Nested MAIL command\r\n").await;
                }
                if from.size > 0 && from.size > self.shared.cfg.max_message_size {
                    return self.fail("552 5.3.4 Message size exceeds fixed maximum message size\r\n").await;
                }
                self.mail_from = Some(from.address);
                self.reply("250 2.1.0 Ok\r\n").await?;
                Ok(Flow::Continue)
            }
            Request::Rcpt { to } => self.rcpt(to.address).await,
            Request::Data => self.data().await,
            Request::Rset => {
                self.reset();
                self.reply("250 2.0.0 Ok\r\n").await?;
                Ok(Flow::Continue)
            }
            Request::Noop { .. } => {
                self.reply("250 2.0.0 Ok\r\n").await?;
                Ok(Flow::Continue)
            }
            Request::Quit => {
                self.reply("221 2.0.0 Bye\r\n").await?;
                Ok(Flow::Close)
            }
            Request::Vrfy { .. } => {
                self.reply("252 2.1.5 Cannot verify the user; will attempt delivery\r\n").await?;
                Ok(Flow::Continue)
            }
            Request::Help { .. } => {
                self.reply("214 2.0.0 See RFC 5321\r\n").await?;
                Ok(Flow::Continue)
            }
            Request::Auth { .. } => self.fail("503 5.5.1 Authentication is not offered on this port\r\n").await,
            Request::Lhlo { .. } | Request::Bdat { .. } | Request::Burl { .. } | Request::Etrn { .. } | Request::Atrn { .. } | Request::Expn { .. } => {
                self.fail("502 5.5.1 Command not implemented\r\n").await
            }
        }
    }

    async fn start_tls(&mut self) -> Result<Flow, InboundError> {
        let Some(acceptor) = self.shared.tls.clone() else {
            return self.fail("454 4.7.0 TLS not available\r\n").await;
        };
        if self.tls {
            return self.fail("503 5.5.1 TLS already active\r\n").await;
        }
        self.reply("220 2.0.0 Ready to start TLS\r\n").await?;
        let placeholder: BoxStream = Box::new(tokio::io::empty());
        let plain = std::mem::replace(&mut self.io, BufReader::new(placeholder)).into_inner();
        let secured = tokio::time::timeout(self.shared.cfg.command_timeout, acceptor.accept(plain))
            .await
            .map_err(|_| InboundError::Io(std::io::Error::new(std::io::ErrorKind::TimedOut, "tls handshake timeout")))?
            .map_err(|e| InboundError::Tls(format!("handshake with {}: {e}", self.remote)))?;
        self.io = BufReader::new(Box::new(secured) as BoxStream);
        self.tls = true;
        // RFC 3207 §4.2: forget everything learned before the handshake.
        self.helo = None;
        self.reset();
        tracing::debug!(peer = %self.remote, "STARTTLS negotiated");
        Ok(Flow::Continue)
    }

    async fn rcpt(&mut self, address: String) -> Result<Flow, InboundError> {
        let Some(mail_from) = self.mail_from.clone() else {
            return self.fail("503 5.5.1 Need MAIL command first\r\n").await;
        };
        if self.rcpts.len() >= self.shared.cfg.max_recipients {
            return self.fail("452 4.5.3 Too many recipients\r\n").await;
        }
        let (route, domain) = match route::classify(&self.shared.cfg, &address) {
            Ok(r) => r,
            Err(reject) => {
                tracing::info!(peer = %self.remote, rcpt = %address, ?reject, "recipient rejected");
                return self.fail(reject.reply()).await;
            }
        };
        if self.shared.cfg.greylisting
            && matches!(route, Route::Mailbox { .. })
            && self.shared.limits.greylist_should_defer(self.remote.ip(), &mail_from, &address)
        {
            self.reply("450 4.7.1 Greylisted, please try again later\r\n").await?;
            return Ok(Flow::Continue);
        }
        self.rcpts.push(AcceptedRcpt { addr: address, route, domain });
        self.reply("250 2.1.5 Ok\r\n").await?;
        Ok(Flow::Continue)
    }

    /// Reads the dot-terminated body (unstuffing via smtp-proto), enforcing the size cap.
    async fn read_data(&mut self) -> Result<Option<Vec<u8>>, InboundError> {
        let max = self.shared.cfg.max_message_size;
        let timeout = self.shared.cfg.data_timeout;
        let mut receiver = DataReceiver::new();
        let mut body = Vec::with_capacity(16 * 1024);
        let mut too_big = false;
        loop {
            let (done, consumed) = {
                let chunk = tokio::time::timeout(timeout, self.io.fill_buf())
                    .await
                    .map_err(|_| InboundError::Io(std::io::Error::new(std::io::ErrorKind::TimedOut, "data timeout")))??;
                if chunk.is_empty() {
                    return Err(InboundError::Io(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "connection closed during DATA")));
                }
                let mut iter = chunk.iter();
                let done = receiver.ingest(&mut iter, &mut body);
                (done, chunk.len() - iter.as_slice().len())
            };
            self.io.consume(consumed);
            if body.len() > max {
                too_big = true;
                body.clear();
            }
            if done {
                break;
            }
        }
        Ok(if too_big { None } else { Some(body) })
    }

    async fn data(&mut self) -> Result<Flow, InboundError> {
        let Some(mail_from) = self.mail_from.clone() else {
            return self.fail("503 5.5.1 Need MAIL command first\r\n").await;
        };
        if self.rcpts.is_empty() {
            return self.fail("503 5.5.1 No valid recipients\r\n").await;
        }
        self.reply("354 End data with <CR><LF>.<CR><LF>\r\n").await?;
        let Some(body) = self.read_data().await? else {
            self.reset();
            return self.fail("552 5.3.4 Message too big for this system\r\n").await;
        };
        let tx = Transaction {
            remote_ip: self.remote.ip(),
            spf_ip: Some(self.remote.ip()),
            helo: self.helo.clone().unwrap_or_default(),
            tls: self.tls,
            mail_from,
            rcpts: std::mem::take(&mut self.rcpts),
        };
        self.reset();
        match self.shared.processor.handle(&tx, body).await {
            Ok(id) => {
                let text = format!("250 2.0.0 Ok: queued as {id}\r\n");
                self.reply(&text).await?;
            }
            Err(e) => {
                tracing::error!(peer = %self.remote, error = %e, "processing failed; asking sender to retry");
                self.reply("451 4.3.0 Temporary local error, please retry\r\n").await?;
            }
        }
        Ok(Flow::Continue)
    }
}

fn parse_error_reply(e: &ParseError) -> &'static str {
    match e {
        ParseError::UnknownCommand | ParseError::NeedsMoreData { .. } => "500 5.5.1 Command unrecognized\r\n",
        ParseError::InvalidSenderAddress => "501 5.1.7 Bad sender address syntax\r\n",
        ParseError::InvalidRecipientAddress => "501 5.1.3 Bad recipient address syntax\r\n",
        ParseError::SyntaxError { .. } => "501 5.5.4 Syntax error in parameters or arguments\r\n",
        ParseError::InvalidParameter { .. } | ParseError::UnsupportedParameter { .. } => "501 5.5.4 Invalid or unsupported parameter\r\n",
        ParseError::ResponseTooLong => "500 5.5.2 Line too long\r\n",
        ParseError::InvalidResponse { .. } => "500 5.5.1 Command unrecognized\r\n",
    }
}
