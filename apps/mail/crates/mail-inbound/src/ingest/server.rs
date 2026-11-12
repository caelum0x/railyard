//! axum server for `POST /inbound/raw` and `GET /inbound/healthz`.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::json;

use crate::error::InboundError;
use crate::ingest::auth::{self, AuthFailure, ReplayCache, Verifier};
use crate::ingest::IngestConfig;
use crate::process::{AcceptedRcpt, Transaction};
use crate::route::{self, RcptReject, Route};
use crate::server::Shared;

pub(crate) struct IngestState {
    pub shared: Arc<Shared>,
    pub cfg: IngestConfig,
    pub replays: ReplayCache,
}

/// The HTTP ingest. Build it from a running [`crate::InboundServer`] (shared
/// processor/storage) or standalone with [`HttpIngest::bind_standalone`].
pub struct HttpIngest {
    state: Arc<IngestState>,
    listener: tokio::net::TcpListener,
}

fn header<'a>(headers: &'a HeaderMap, name: &'static str) -> Result<&'a str, AuthFailure> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or(AuthFailure::MissingHeader(name))
}

fn error(status: StatusCode, code: &str, detail: impl Into<String>) -> Response {
    (status, Json(json!({ "error": code, "detail": detail.into() }))).into_response()
}

fn route_label(rcpts: &[AcceptedRcpt]) -> &'static str {
    let mut label = "unparsed";
    for r in rcpts {
        label = match &r.route {
            Route::Mailbox { .. } | Route::RoleAccount { .. } => return "message",
            Route::Bounce { .. } => "bounce",
            Route::DmarcReports if label != "bounce" => "dmarc_report",
            Route::TlsReports if label != "bounce" && label != "dmarc_report" => "tlsrpt_report",
            _ => label,
        };
    }
    label
}

/// `(status, error code, detail)` for a refused recipient.
type Refusal = (StatusCode, &'static str, String);

/// Classifies every envelope recipient; the first rejection wins so the
/// Worker can refuse the message at SMTP time with the right code.
fn classify_all(state: &IngestState, to: &str) -> Result<Vec<AcceptedRcpt>, Refusal> {
    let mut rcpts = Vec::new();
    for addr in to.split(',').map(str::trim).filter(|a| !a.is_empty()) {
        match route::classify(&state.shared.cfg, addr) {
            Ok((route, domain)) => rcpts.push(AcceptedRcpt {
                addr: addr.to_owned(),
                route,
                domain,
            }),
            Err(RcptReject::BadSyntax) => return Err((StatusCode::UNPROCESSABLE_ENTITY, "bad_recipient_syntax", addr.to_owned())),
            Err(RcptReject::RelayDenied) => return Err((StatusCode::FORBIDDEN, "relay_denied", format!("{addr}: not one of our domains"))),
            Err(RcptReject::UnknownUser) => return Err((StatusCode::NOT_FOUND, "unknown_recipient", addr.to_owned())),
        }
    }
    if rcpts.is_empty() {
        return Err((StatusCode::UNPROCESSABLE_ENTITY, "bad_recipient_syntax", "empty envelope to".to_owned()));
    }
    Ok(rcpts)
}

async fn ingest_raw(
    State(state): State<Arc<IngestState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if body.len() > state.cfg.max_body {
        return error(StatusCode::PAYLOAD_TOO_LARGE, "too_large", format!("{} bytes > {}", body.len(), state.cfg.max_body));
    }
    let auth_result = (|| {
        let ts = header(&headers, auth::HEADER_TIMESTAMP)?;
        let from = headers
            .get(auth::HEADER_FROM)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .unwrap_or("");
        let to = header(&headers, auth::HEADER_TO)?;
        let sig = header(&headers, auth::HEADER_SIGNATURE)?;
        let verifier = Verifier {
            secret: &state.cfg.secret,
            max_skew: state.cfg.max_skew,
            replay_window: state.cfg.replay_window,
            replays: &state.replays,
        };
        verifier.verify(ts, from, to, sig, &body)?;
        Ok::<(String, String), AuthFailure>((from.to_owned(), to.to_owned()))
    })();
    let (mail_from, to) = match auth_result {
        Ok(v) => v,
        Err(f) => {
            tracing::warn!(%peer, reason = %f.reason(), "ingest request rejected");
            return error(StatusCode::UNAUTHORIZED, "unauthorized", f.reason());
        }
    };
    let rcpts = match classify_all(&state, &to) {
        Ok(r) => r,
        Err((status, code, detail)) => {
            tracing::info!(%peer, to = %to, code, "ingest recipient refused");
            return error(status, code, detail);
        }
    };
    let spf_ip: Option<IpAddr> = headers
        .get(auth::HEADER_REMOTE_IP)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse().ok());
    let kind = route_label(&rcpts);
    let tx = Transaction {
        remote_ip: peer.ip(),
        spf_ip,
        helo: headers
            .get("x-scribase-via")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("cloudflare-email-routing")
            .to_owned(),
        tls: true,
        mail_from,
        rcpts,
    };
    match state.shared.processor.handle(&tx, body.to_vec()).await {
        Ok(id) => {
            tracing::info!(%peer, id, kind, to = %to, "ingest accepted");
            (StatusCode::ACCEPTED, Json(json!({ "accepted": true, "id": id, "kind": kind }))).into_response()
        }
        Err(e) => {
            tracing::error!(%peer, error = %e, "ingest processing failed");
            error(StatusCode::INTERNAL_SERVER_ERROR, "processing_failed", "stored nothing; retry later")
        }
    }
}

async fn healthz() -> Json<serde_json::Value> {
    Json(json!({ "ok": true, "service": "mail-inbound-http-ingest" }))
}

impl HttpIngest {
    pub(crate) async fn bind_with(shared: Arc<Shared>, cfg: IngestConfig) -> Result<Self, InboundError> {
        let listener = tokio::net::TcpListener::bind(cfg.listen).await?;
        tracing::info!(listen = %listener.local_addr()?, max_skew_secs = cfg.max_skew.as_secs(), "inbound HTTP ingest listening");
        Ok(HttpIngest {
            state: Arc::new(IngestState {
                shared,
                cfg,
                replays: ReplayCache::default(),
            }),
            listener,
        })
    }

    /// Without an SMTP listener: builds verifier, storage and processor from
    /// `inbound` and serves only HTTP. This is the production shape when
    /// Cloudflare Email Routing is the MX.
    pub async fn bind_standalone(
        inbound: crate::InboundConfig,
        cfg: IngestConfig,
        sink: Arc<dyn crate::InboundSink>,
    ) -> Result<Self, InboundError> {
        let shared = Shared::build(inbound, sink).await?;
        Self::bind_with(shared, cfg).await
    }

    pub fn local_addr(&self) -> Result<SocketAddr, InboundError> {
        Ok(self.listener.local_addr()?)
    }

    pub async fn run(self) -> Result<(), InboundError> {
        let app = Router::new()
            .route("/inbound/raw", post(ingest_raw))
            .route("/inbound/healthz", get(healthz))
            .with_state(self.state);
        axum::serve(self.listener, app.into_make_service_with_connect_info::<SocketAddr>())
            .await
            .map_err(InboundError::Io)
    }
}
