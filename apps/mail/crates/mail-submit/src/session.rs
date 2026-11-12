//! One SMTP submission session (RFC 5321 + RFC 6409), as a state machine
//! over any async stream. TLS upgrade is driven by the caller in `lib.rs`;
//! the AUTH exchange lives in `session_auth.rs`.

use std::net::SocketAddr;
use std::sync::Arc;

use mail_core::address::Mailbox;
use smtp_proto::{Error as ParseError, Request};
use tokio::io::{AsyncRead, AsyncWrite, BufReader};
use tokio_rustls::TlsAcceptor;

use crate::config::SubmitConfig;
use crate::core_adapter::{CoreDeps, KeyContext};
use crate::error::Reply;
use crate::limits::Limits;
use crate::message;
use crate::proto::{self, DataBody, LineError, MAX_COMMAND_LINE};
use crate::session_auth::handle_auth;

/// Shared, per-server inputs for every session.
#[derive(Clone)]
pub struct SessionContext {
    pub cfg: Arc<SubmitConfig>,
    pub deps: CoreDeps,
    pub limits: Limits,
    pub acceptor: TlsAcceptor,
}

/// Why the command loop returned.
pub enum Outcome {
    /// Connection is finished (QUIT, EOF, fatal reply or error).
    Done,
    /// Client asked for STARTTLS and we replied 220; upgrade the stream.
    StartTls,
}

/// Mutable session state carried across the TLS upgrade.
#[derive(Default)]
pub struct State {
    pub tls: bool,
    pub helo: Option<String>,
    pub key: Option<KeyContext>,
    mail_from: Option<String>,
    rcpts: Vec<String>,
    errors: u32,
}

impl State {
    /// Fresh state for a connection whose transport is already encrypted.
    pub fn encrypted() -> Self {
        Self {
            tls: true,
            ..Self::default()
        }
    }

    fn reset_transaction(&mut self) {
        self.mail_from = None;
        self.rcpts.clear();
    }
}

/// What one command produced.
pub enum Step {
    Reply(Reply),
    /// An already-formatted multi-line response (EHLO).
    Raw(String),
    Quit,
    StartTls,
    /// The peer went away mid-command.
    Close,
}

const MAX_ERRORS: u32 = 10;

/// Run the command loop until QUIT / STARTTLS / failure. The stream is
/// returned so a STARTTLS upgrade can wrap it.
pub async fn run<S>(io: S, state: &mut State, ctx: &SessionContext, peer: SocketAddr) -> (S, Outcome)
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut io = BufReader::new(io);
    let timeout = ctx.cfg.command_timeout;
    loop {
        let line = match proto::read_line(&mut io, MAX_COMMAND_LINE, timeout).await {
            Ok(l) => l,
            Err(LineError::TooLong) => {
                if reply(&mut io, &Reply::new(500, "5.5.2", "Line too long")).await.is_err() {
                    return (io.into_inner(), Outcome::Done);
                }
                continue;
            }
            Err(LineError::Timeout) => {
                let _ = reply(&mut io, &Reply::new(421, "4.4.2", "Idle timeout, closing")).await;
                return (io.into_inner(), Outcome::Done);
            }
            Err(LineError::Eof) | Err(LineError::Io(_)) => return (io.into_inner(), Outcome::Done),
        };

        let step = match Request::parse(&mut line.iter()) {
            Ok(req) => handle(req, &mut io, state, ctx, peer).await,
            Err(e) => Step::Reply(parse_error_reply(e)),
        };
        match step {
            Step::Reply(r) => {
                let fatal = r.closes_connection();
                if r.code >= 400 {
                    state.errors += 1;
                }
                if reply(&mut io, &r).await.is_err() || fatal {
                    return (io.into_inner(), Outcome::Done);
                }
                if state.errors >= MAX_ERRORS {
                    let _ = reply(&mut io, &Reply::new(421, "4.7.0", "Too many errors")).await;
                    return (io.into_inner(), Outcome::Done);
                }
            }
            Step::Raw(text) => {
                if proto::send_raw(&mut io, &text).await.is_err() {
                    return (io.into_inner(), Outcome::Done);
                }
            }
            Step::Quit => {
                let _ = reply(&mut io, &Reply::new(221, "2.0.0", "Bye")).await;
                return (io.into_inner(), Outcome::Done);
            }
            Step::StartTls => {
                if reply(&mut io, &Reply::new(220, "2.0.0", "Ready to start TLS")).await.is_err() {
                    return (io.into_inner(), Outcome::Done);
                }
                return (io.into_inner(), Outcome::StartTls);
            }
            Step::Close => return (io.into_inner(), Outcome::Done),
        }
    }
}

async fn reply<W: AsyncWrite + Unpin>(io: &mut W, r: &Reply) -> std::io::Result<()> {
    proto::send(io, r).await
}

fn parse_error_reply(e: ParseError) -> Reply {
    match e {
        ParseError::UnknownCommand => Reply::new(500, "5.5.1", "Command unrecognized"),
        ParseError::SyntaxError { syntax } => Reply::syntax(&format!("Syntax: {syntax}")),
        ParseError::InvalidSenderAddress => Reply::new(553, "5.1.7", "Bad sender address syntax"),
        ParseError::InvalidRecipientAddress => {
            Reply::new(553, "5.1.3", "Bad recipient address syntax")
        }
        ParseError::InvalidParameter { param } => {
            Reply::syntax(&format!("Invalid parameter {param}"))
        }
        ParseError::UnsupportedParameter { param } => {
            Reply::new(555, "5.5.4", format!("Unsupported parameter {param}"))
        }
        ParseError::NeedsMoreData { .. }
        | ParseError::ResponseTooLong
        | ParseError::InvalidResponse { .. } => Reply::new(500, "5.5.2", "Syntax error"),
    }
}

async fn handle<S>(
    req: Request<std::borrow::Cow<'_, str>>,
    io: &mut BufReader<S>,
    state: &mut State,
    ctx: &SessionContext,
    peer: SocketAddr,
) -> Step
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    match req {
        Request::Ehlo { host } | Request::Lhlo { host } => {
            state.helo = Some(host.to_string());
            state.reset_transaction();
            Step::Raw(proto::ehlo_response(&ctx.cfg, state.tls))
        }
        Request::Helo { host } => {
            state.helo = Some(host.to_string());
            state.reset_transaction();
            Step::Reply(Reply::new(250, "2.0.0", format!("{} Hello", ctx.cfg.hostname)))
        }
        Request::StartTls => {
            if state.tls {
                Step::Reply(Reply::new(554, "5.5.1", "TLS already active"))
            } else {
                Step::StartTls
            }
        }
        Request::Auth {
            mechanism,
            initial_response,
        } => handle_auth(mechanism, &initial_response, io, state, ctx, peer).await,
        Request::Mail { from } => handle_mail(from, state, ctx).await,
        Request::Rcpt { to } => handle_rcpt(to.address.as_ref(), state, ctx),
        Request::Data => handle_data(io, state, ctx, peer).await,
        Request::Rset => {
            state.reset_transaction();
            Step::Reply(Reply::ok("Ok"))
        }
        Request::Noop { .. } => Step::Reply(Reply::ok("Ok")),
        Request::Quit => Step::Quit,
        Request::Help { .. } => Step::Reply(Reply::new(
            214,
            "2.0.0",
            "Submission only: EHLO, STARTTLS, AUTH PLAIN|LOGIN (user scribase, password sk_...), MAIL, RCPT, DATA, RSET, NOOP, QUIT",
        )),
        Request::Vrfy { .. } | Request::Expn { .. } => {
            Step::Reply(Reply::new(252, "2.5.2", "Cannot verify; send anyway"))
        }
        Request::Bdat { .. }
        | Request::Etrn { .. }
        | Request::Atrn { .. }
        | Request::Burl { .. } => Step::Reply(Reply::new(502, "5.5.1", "Command not implemented")),
    }
}

async fn handle_mail(
    from: smtp_proto::MailFrom<std::borrow::Cow<'_, str>>,
    state: &mut State,
    ctx: &SessionContext,
) -> Step {
    let Some(key) = &state.key else {
        return Step::Reply(Reply::auth_required());
    };
    if state.mail_from.is_some() {
        return Step::Reply(Reply::bad_sequence("Nested MAIL command"));
    }
    if from.size > ctx.cfg.max_message_bytes {
        return Step::Reply(Reply::too_big());
    }
    let address = from.address.trim();
    if address.is_empty() {
        return Step::Reply(Reply::new(553, "5.1.8", "Null sender is not accepted on submission"));
    }
    let Ok(mailbox) = Mailbox::parse(address) else {
        return Step::Reply(Reply::new(553, "5.1.7", "Bad sender address syntax"));
    };
    match ctx.deps.sender_domain_allowed(key, &mailbox.domain()).await {
        Ok(true) => {
            state.mail_from = Some(mailbox.address);
            Step::Reply(Reply::ok("Ok"))
        }
        Ok(false) => Step::Reply(Reply::sender_rejected(&format!(
            "Sender address rejected: domain {} is not verified for this API key",
            mailbox.domain()
        ))),
        Err(e) => {
            tracing::error!(error = %e, "domain lookup failed");
            Step::Reply(Reply::temp_failure("Temporary failure checking sender domain"))
        }
    }
}

fn handle_rcpt(address: &str, state: &mut State, ctx: &SessionContext) -> Step {
    if state.key.is_none() {
        // Unauthenticated relay attempt: never accept recipients.
        return Step::Reply(Reply::auth_required());
    }
    if state.mail_from.is_none() {
        return Step::Reply(Reply::bad_sequence("MAIL FROM required first"));
    }
    let Ok(mailbox) = Mailbox::parse(address.trim()) else {
        return Step::Reply(Reply::new(553, "5.1.3", "Bad recipient address syntax"));
    };
    if state.rcpts.len() >= ctx.cfg.max_recipients {
        return Step::Reply(Reply::new(452, "4.5.3", "Too many recipients"));
    }
    if !state
        .rcpts
        .iter()
        .any(|r| r.eq_ignore_ascii_case(&mailbox.address))
    {
        state.rcpts.push(mailbox.address);
    }
    Step::Reply(Reply::new(250, "2.1.5", "Ok"))
}

async fn handle_data<S>(
    io: &mut BufReader<S>,
    state: &mut State,
    ctx: &SessionContext,
    peer: SocketAddr,
) -> Step
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let Some(key) = state.key.clone() else {
        return Step::Reply(Reply::auth_required());
    };
    if state.mail_from.is_none() {
        return Step::Reply(Reply::bad_sequence("MAIL FROM required first"));
    }
    if state.rcpts.is_empty() {
        return Step::Reply(Reply::bad_sequence("RCPT TO required first"));
    }
    if proto::send_raw(io, "354 End data with <CR><LF>.<CR><LF>\r\n").await.is_err() {
        return Step::Close;
    }
    let body = match proto::read_data(io, ctx.cfg.max_message_bytes, ctx.cfg.command_timeout).await {
        Ok(DataBody::Complete(b)) => b,
        Ok(DataBody::TooLarge) => {
            state.reset_transaction();
            return Step::Reply(Reply::too_big());
        }
        Err(_) => return Step::Close,
    };
    let rcpts = std::mem::take(&mut state.rcpts);
    state.mail_from = None;
    Step::Reply(submit(&body, &rcpts, &key, ctx, peer).await)
}

/// Sanitize, policy-check the From header, enqueue the bytes verbatim.
async fn submit(
    raw: &[u8],
    rcpts: &[String],
    key: &KeyContext,
    ctx: &SessionContext,
    peer: SocketAddr,
) -> Reply {
    let prepared = match message::prepare(raw, rcpts) {
        Ok(p) => p,
        Err(r) => return r,
    };
    match ctx.deps.sender_domain_allowed(key, &prepared.from_domain).await {
        Ok(true) => {}
        Ok(false) => {
            return Reply::sender_rejected(&format!(
                "From header domain {} is not verified for this API key",
                prepared.from_domain
            ))
        }
        Err(e) => {
            tracing::error!(error = %e, "domain lookup failed");
            return Reply::temp_failure("Temporary failure checking sender domain");
        }
    }
    match ctx.deps.enqueue(key, &prepared.raw, rcpts).await {
        Ok(id) => {
            tracing::info!(peer = %peer, key = %key.name, email = %id, rcpts = rcpts.len(), bytes = prepared.raw.len(), "smtp submission accepted");
            Reply::ok(id.to_string())
        }
        Err(r) => {
            tracing::warn!(peer = %peer, key = %key.name, code = r.code, reason = %r.text, "smtp submission rejected");
            r
        }
    }
}
