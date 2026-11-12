//! `POST /hooks/supabase/{slug}`: the endpoint Supabase Auth calls.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::Json;
use mail_types::SendError;
use serde_json::{json, Value};
use time::OffsetDateTime;

use crate::core_adapter::send_for_account;
use crate::error::{HookError, Result};
use crate::payload::HookPayload;
use crate::projects::{self, DeliveryRecord};
use crate::render;
use crate::signature::{self, SignatureHeaders};
use crate::HookState;

fn header<'a>(headers: &'a HeaderMap, name: &str) -> Result<&'a str> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| HookError::Unauthorized(format!("missing {name} header")))
}

pub async fn receive(
    State(state): State<HookState>,
    Path(slug): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>> {
    let project = projects::by_slug(&state.pool, &slug)
        .await?
        .ok_or(HookError::NotFound("hook project"))?;

    let sig = SignatureHeaders {
        id: header(&headers, "webhook-id")?,
        timestamp: header(&headers, "webhook-timestamp")?,
        signature: header(&headers, "webhook-signature")?,
    };
    signature::verify(
        &project.hook_secret,
        &sig,
        &body,
        OffsetDateTime::now_utc().unix_timestamp(),
        state.cfg.timestamp_tolerance_secs,
    )?;

    if projects::delivery_exists(&state.pool, project.id, sig.id).await? {
        tracing::info!(project = %project.slug, webhook_id = sig.id, "duplicate hook call ignored");
        return Ok(Json(json!({})));
    }

    let payload: HookPayload = serde_json::from_slice(&body)
        .map_err(|e| HookError::BadRequest(format!("invalid hook payload: {e}")))?;
    let action_type = payload.email_data.email_action_type.clone();
    let planned = render::plan(&project, &payload)?;
    let recipients: Vec<String> = planned.iter().map(|p| p.recipient.clone()).collect();

    let mut email_ids = Vec::with_capacity(planned.len());
    for p in planned {
        match send_for_account(&state.store, &state.core_cfg, project.account_id, p.email).await {
            Ok(id) => email_ids.push(id),
            Err(e) => {
                let err = send_error(e);
                let message = err.to_string();
                let _ = projects::record_delivery(
                    &state.pool,
                    DeliveryRecord {
                        project_id: project.id,
                        webhook_id: sig.id,
                        action_type: &action_type,
                        recipients: &recipients,
                        email_ids: &email_ids,
                        status: "failed",
                        error: Some(&message),
                    },
                )
                .await;
                tracing::warn!(project = %project.slug, action = %action_type, error = %err, "hook send failed");
                return Err(err);
            }
        }
    }
    projects::record_delivery(
        &state.pool,
        DeliveryRecord {
            project_id: project.id,
            webhook_id: sig.id,
            action_type: &action_type,
            recipients: &recipients,
            email_ids: &email_ids,
            status: "sent",
            error: None,
        },
    )
    .await?;
    tracing::info!(project = %project.slug, action = %action_type, emails = ?email_ids, "hook email enqueued");
    Ok(Json(json!({})))
}

fn send_error(e: SendError) -> HookError {
    match e {
        SendError::Suppressed => HookError::Unprocessable("recipient is on the suppression list".into()),
        SendError::UnverifiedDomain => {
            HookError::Unprocessable("the project's from domain is not verified".into())
        }
        SendError::Other(m) => HookError::Send(m),
    }
}
