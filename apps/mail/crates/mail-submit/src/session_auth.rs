//! The AUTH exchange (RFC 4954): PLAIN and LOGIN, TLS-only, with per-IP
//! failure lockout. Called from the session command loop.

use std::net::SocketAddr;

use smtp_proto::{AUTH_LOGIN, AUTH_PLAIN};
use tokio::io::{AsyncRead, AsyncWrite, BufReader};

use crate::auth::{self, Credentials};
use crate::config::SubmitConfig;
use crate::error::Reply;
use crate::proto::{self, LineError, MAX_COMMAND_LINE};
use crate::session::{SessionContext, State, Step};

pub async fn handle_auth<S>(
    mechanism: u64,
    initial: &str,
    io: &mut BufReader<S>,
    state: &mut State,
    ctx: &SessionContext,
    peer: SocketAddr,
) -> Step
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    if !state.tls {
        return Step::Reply(Reply::tls_required());
    }
    if state.key.is_some() {
        return Step::Reply(Reply::bad_sequence("Already authenticated"));
    }
    let creds = match mechanism {
        AUTH_PLAIN => match auth_plain(initial, io, ctx).await {
            Ok(Some(c)) => c,
            Ok(None) => return Step::Reply(Reply::new(501, "5.5.2", "Invalid AUTH response")),
            Err(step) => return step,
        },
        AUTH_LOGIN => match auth_login(initial, io, ctx).await {
            Ok(Some(c)) => c,
            Ok(None) => return Step::Reply(Reply::new(501, "5.5.2", "Invalid AUTH response")),
            Err(step) => return step,
        },
        _ => return Step::Reply(Reply::new(504, "5.5.4", "Unrecognized authentication type")),
    };
    verify_credentials(creds, state, ctx, peer).await
}

async fn verify_credentials(
    creds: Credentials,
    state: &mut State,
    ctx: &SessionContext,
    peer: SocketAddr,
) -> Step {
    let user_ok = auth::username_accepted(&creds.username, SubmitConfig::USERNAMES);
    let key = if user_ok {
        match ctx.deps.authenticate_api_key(&creds.password).await {
            Ok(k) => k,
            Err(e) => {
                tracing::error!(error = %e, "api key lookup failed");
                return Step::Reply(Reply::temp_failure("Temporary authentication failure"));
            }
        }
    } else {
        None
    };
    match key {
        Some(k) => {
            ctx.limits.record_auth_success(peer.ip());
            tracing::info!(peer = %peer, key = %k.key_name, "smtp auth ok");
            state.key = Some(k);
            Step::Reply(Reply::new(235, "2.7.0", "Authentication succeeded"))
        }
        None => {
            let locked = ctx.limits.record_auth_failure(peer.ip());
            tracing::warn!(peer = %peer, user = %creds.username, locked, "smtp auth failed");
            if locked {
                Step::Reply(Reply::too_many_auth_failures())
            } else {
                Step::Reply(Reply::auth_failed())
            }
        }
    }
}

/// Read one SASL continuation line after a `334` challenge.
async fn sasl_line<S>(
    io: &mut BufReader<S>,
    ctx: &SessionContext,
    challenge: &str,
) -> Result<String, Step>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    if proto::send_raw(io, &format!("334 {challenge}\r\n")).await.is_err() {
        return Err(Step::Close);
    }
    let line = match proto::read_line(io, MAX_COMMAND_LINE, ctx.cfg.command_timeout).await {
        Ok(l) => l,
        Err(LineError::TooLong) => {
            return Err(Step::Reply(Reply::new(500, "5.5.2", "Line too long")))
        }
        Err(_) => return Err(Step::Close),
    };
    let text = String::from_utf8_lossy(proto::strip_eol(&line)).into_owned();
    if text.trim() == "*" {
        return Err(Step::Reply(Reply::new(501, "5.7.0", "Authentication cancelled")));
    }
    Ok(text)
}

async fn auth_plain<S>(
    initial: &str,
    io: &mut BufReader<S>,
    ctx: &SessionContext,
) -> Result<Option<Credentials>, Step>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let response = if initial.trim().is_empty() {
        sasl_line(io, ctx, "").await?
    } else {
        initial.to_string()
    };
    Ok(auth::parse_plain(&response))
}

async fn auth_login<S>(
    initial: &str,
    io: &mut BufReader<S>,
    ctx: &SessionContext,
) -> Result<Option<Credentials>, Step>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let username_b64 = if initial.trim().is_empty() {
        sasl_line(io, ctx, &auth::challenge("Username:")).await?
    } else {
        initial.to_string()
    };
    let password_b64 = sasl_line(io, ctx, &auth::challenge("Password:")).await?;
    let (Some(username), Some(password)) =
        (auth::decode_b64(&username_b64), auth::decode_b64(&password_b64))
    else {
        return Ok(None);
    };
    Ok(Some(Credentials { username, password }))
}
