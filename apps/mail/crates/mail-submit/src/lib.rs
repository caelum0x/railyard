//! # mail-submit
//!
//! SMTP submission for Scribase Mail: port 587 (STARTTLS) and 465 (implicit
//! TLS). Clients authenticate with `AUTH PLAIN` or `AUTH LOGIN` over TLS,
//! username `scribase` (or `resend`), password an `sk_` API key. Accepted
//! messages are parsed and handed to `mail-core`'s normal queue, so they get
//! the same DKIM signing, suppression, tracking, webhooks and logs as
//! `POST /emails`, tagged `source=smtp`.
//!
//! Independent implementation, written without reference to useSend or
//! Stalwart server source. Protocol per RFC 5321, 6409, 3207, 4954, 4616,
//! 1870, 6152, 6531, 2920.

pub mod auth;
pub mod config;
pub mod core_adapter;
pub mod error;
pub mod limits;
pub mod message;
pub mod proto;
pub mod session;
pub mod session_auth;
pub mod tls;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use tokio::net::{TcpListener, TcpStream};

pub use config::SubmitConfig;
pub use core_adapter::CoreDeps;
pub use error::SubmitError;

use error::Reply;
use limits::{Limits, Refusal};
use session::{Outcome, SessionContext, State};

/// Build listeners for the configured ports and serve forever. Runs
/// embedded (from mail-server) or from the `mail-submit` binary.
pub async fn serve(cfg: SubmitConfig, deps: CoreDeps) -> Result<(), SubmitError> {
    let acceptor = tls::acceptor_from_files(&cfg.tls)?;
    let limits = Limits::new(
        cfg.max_connections,
        cfg.max_connections_per_ip,
        cfg.connections_per_minute,
        cfg.auth_failures_before_lockout,
        cfg.auth_lockout,
    );
    let ctx = SessionContext {
        cfg: Arc::new(cfg),
        deps,
        limits: limits.clone(),
        acceptor,
    };

    let mut tasks = tokio::task::JoinSet::new();
    if let Some(addr) = ctx.cfg.starttls_addr {
        let listener = bind(addr).await?;
        tracing::info!(%addr, "smtp submission listening (STARTTLS)");
        tasks.spawn(accept_loop(listener, ctx.clone(), false));
    }
    if let Some(addr) = ctx.cfg.implicit_tls_addr {
        let listener = bind(addr).await?;
        tracing::info!(%addr, "smtp submission listening (implicit TLS)");
        tasks.spawn(accept_loop(listener, ctx.clone(), true));
    }
    tasks.spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
            limits.sweep();
        }
    });
    while let Some(res) = tasks.join_next().await {
        if let Err(e) = res {
            tracing::error!(error = %e, "submission listener task ended");
        }
    }
    Ok(())
}

async fn bind(addr: SocketAddr) -> Result<TcpListener, SubmitError> {
    TcpListener::bind(addr)
        .await
        .map_err(|e| SubmitError::Bind(addr.to_string(), e))
}

async fn accept_loop(listener: TcpListener, ctx: SessionContext, implicit_tls: bool) {
    loop {
        let (stream, peer) = match listener.accept().await {
            Ok(x) => x,
            Err(e) => {
                tracing::warn!(error = %e, "accept failed");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        let ctx = ctx.clone();
        tokio::spawn(async move {
            handle_connection(stream, peer, ctx, implicit_tls).await;
        });
    }
}

async fn handle_connection(stream: TcpStream, peer: SocketAddr, ctx: SessionContext, implicit_tls: bool) {
    let _ticket = match ctx.limits.admit(peer.ip()) {
        Ok(t) => t,
        Err(refusal) => {
            tracing::warn!(%peer, ?refusal, "connection refused");
            refuse(stream, &ctx, refusal, implicit_tls).await;
            return;
        }
    };
    let _ = stream.set_nodelay(true);
    let banner = Reply::new(220, "2.0.0", format!("{} ESMTP Scribase Mail", ctx.cfg.hostname));

    if implicit_tls {
        let mut tls = match ctx.acceptor.accept(stream).await {
            Ok(t) => t,
            Err(e) => {
                tracing::debug!(%peer, error = %e, "implicit TLS handshake failed");
                return;
            }
        };
        let mut state = State::encrypted();
        if proto::send(&mut tls, &banner).await.is_err() {
            return;
        }
        let _ = session::run(tls, &mut state, &ctx, peer).await;
        return;
    }

    let mut plain = stream;
    if proto::send(&mut plain, &banner).await.is_err() {
        return;
    }
    let mut state = State::default();
    let (plain, outcome) = session::run(plain, &mut state, &ctx, peer).await;
    if !matches!(outcome, Outcome::StartTls) {
        return;
    }
    let tls = match ctx.acceptor.accept(plain).await {
        Ok(t) => t,
        Err(e) => {
            tracing::debug!(%peer, error = %e, "STARTTLS handshake failed");
            return;
        }
    };
    // RFC 3207: forget everything learned before the handshake.
    let mut state = State::encrypted();
    let _ = session::run(tls, &mut state, &ctx, peer).await;
}

/// Tell a refused client why, then drop it. Over implicit TLS we must
/// handshake first to say anything; a failed handshake is fine too.
async fn refuse(stream: TcpStream, ctx: &SessionContext, refusal: Refusal, implicit_tls: bool) {
    let reply = match refusal {
        Refusal::TooManyConnections => Reply::new(421, "4.7.0", "Too many connections, try again later"),
        Refusal::RateLimited => Reply::new(421, "4.7.0", "Connection rate exceeded, try again later"),
        Refusal::LockedOut => Reply::too_many_auth_failures(),
    };
    if implicit_tls {
        if let Ok(mut tls) = ctx.acceptor.accept(stream).await {
            let _ = proto::send(&mut tls, &reply).await;
        }
    } else {
        let mut stream = stream;
        let _ = proto::send(&mut stream, &reply).await;
    }
}
