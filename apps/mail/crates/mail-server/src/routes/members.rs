//! `/accounts/{id}/members` and invitations. Inviting sends a magic-link-style
//! email through `CoreSender` (system account); the invitee joins either by
//! opening the link while signed in, or automatically on first login with
//! that address (mail-auth proves inbox ownership).

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use mail_core::account::Role;
use mail_core::address::Mailbox;
use mail_core::apikey::{hash_token, random_url_token};
use mail_core::store::{AuditRecord, NewInvite};
use mail_core::CoreSender;
use mail_types::{EmailSender, OutgoingEmail};
use serde::Deserialize;
use serde_json::{json, Value};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::auth::{Auth, Capability, Principal, UserAuth};
use crate::error::ApiError;
use crate::state::AppState;
use crate::views;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/accounts/{id}/members", get(list).post(invite))
        .route(
            "/accounts/{id}/members/{user_id}",
            axum::routing::patch(set_role).delete(remove),
        )
        .route(
            "/accounts/{id}/invites/{invite_id}",
            axum::routing::delete(revoke_invite),
        )
        .route("/accounts/invites/{token}", get(invite_page))
        .route("/accounts/invites/{token}/accept", post(accept_invite))
}

fn ensure_same_account(auth: &Auth, id: Uuid) -> Result<(), ApiError> {
    if auth.account_id() == id {
        Ok(())
    } else {
        Err(ApiError::not_found())
    }
}

fn caller_role(auth: &Auth) -> Role {
    match &auth.principal {
        Principal::User { role, .. } => *role,
        Principal::ApiKey(_) => Role::Viewer,
    }
}

fn parse_role(raw: Option<&str>) -> Result<Role, ApiError> {
    raw.and_then(Role::parse)
        .ok_or_else(|| ApiError::validation("`role` must be owner, admin, developer or viewer."))
}

/// Only an owner may grant or take away ownership.
fn check_role_grant(caller: Role, target: Role) -> Result<(), ApiError> {
    if target == Role::Owner && caller != Role::Owner {
        return Err(ApiError::forbidden(
            "Only an owner can grant the owner role.",
        ));
    }
    Ok(())
}

async fn audit(
    state: &AppState,
    auth: &Auth,
    action: &str,
    target_id: &str,
    detail: Value,
) -> Result<(), ApiError> {
    state
        .store
        .audit(AuditRecord {
            account_id: auth.account_id(),
            actor: &auth.actor(),
            action,
            target_type: "member",
            target_id: Some(target_id.to_string()),
            detail,
        })
        .await?;
    Ok(())
}

async fn list(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    ensure_same_account(&auth, id)?;
    auth.require(Capability::Read)?;
    let members = state.store.list_members(id).await?;
    let invites = state.store.list_pending_invites(id).await?;
    let mut body = views::list(members.iter().map(views::member).collect(), false);
    if let Some(obj) = body.as_object_mut() {
        obj.insert(
            "pending_invites".into(),
            Value::Array(invites.iter().map(views::invite).collect()),
        );
    }
    Ok(Json(body))
}

#[derive(Debug, Deserialize)]
struct InviteBody {
    email: Option<String>,
    role: Option<String>,
}

fn invite_email(account_name: &str, inviter: &str, link: &str, role: Role) -> (String, String) {
    let text = format!(
        "{inviter} invited you to the \"{account_name}\" account on Scribase Mail as {}.\n\nOpen this link to join:\n{link}\n\nIf you were not expecting this, ignore this email.\n",
        role.as_str()
    );
    let html = format!(
        "<p>{} invited you to the <strong>{}</strong> account on Scribase Mail as {}.</p><p><a href=\"{link}\">Accept the invitation</a></p><p>If you were not expecting this, ignore this email.</p>",
        escape(inviter),
        escape(account_name),
        role.as_str()
    );
    (text, html)
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

async fn invite(
    State(state): State<AppState>,
    auth: Auth,
    Path(id): Path<Uuid>,
    body: Json<InviteBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    ensure_same_account(&auth, id)?;
    auth.require(Capability::Members)?;
    let email = body
        .0
        .email
        .as_deref()
        .ok_or_else(|| ApiError::missing_field("`email` is required."))?;
    let email = Mailbox::parse(email)?.address.to_ascii_lowercase();
    let role = parse_role(body.0.role.as_deref().or(Some("developer")))?;
    if role == Role::Owner {
        return Err(ApiError::validation(
            "Invite as admin, developer or viewer; promote to owner afterwards.",
        ));
    }
    let token = random_url_token();
    let invite = state
        .store
        .insert_invite(NewInvite {
            account_id: id,
            email: &email,
            role,
            token_hash: &hash_token(&token),
            invited_by: &auth.actor().label.unwrap_or_default(),
            expires_at: OffsetDateTime::now_utc() + state.invite_ttl,
        })
        .await?;
    let link = format!(
        "{}/accounts/invites/{token}",
        state.cfg.public_base_url.trim_end_matches('/')
    );
    let sent = send_invite_email(&state, &auth, &email, &link, role).await;
    audit(
        &state,
        &auth,
        "member.invited",
        &email,
        json!({ "role": role.as_str(), "email_sent": sent }),
    )
    .await?;
    let mut out = views::invite(&invite);
    if let Some(obj) = out.as_object_mut() {
        obj.insert("email_sent".into(), Value::Bool(sent));
    }
    Ok((StatusCode::CREATED, Json(out)))
}

/// Deliver the invitation through the normal queue. Failures are logged and
/// reported as `email_sent: false`; the invite itself stands.
async fn send_invite_email(
    state: &AppState,
    auth: &Auth,
    to: &str,
    link: &str,
    role: Role,
) -> bool {
    let Some(from) = state.system_from.clone() else {
        tracing::warn!("SYSTEM_FROM_ADDRESS not set; invitation created but no email sent");
        return false;
    };
    let inviter = auth.actor().label.unwrap_or_else(|| "A teammate".into());
    let (text, html) = invite_email(&auth.account.name, &inviter, link, role);
    let sender: Arc<dyn EmailSender> =
        Arc::new(CoreSender::new(state.store.clone(), state.cfg.clone()));
    let message = OutgoingEmail {
        from,
        to: vec![to.to_string()],
        subject: format!("You're invited to {} on Scribase Mail", auth.account.name),
        html: Some(html),
        text: Some(text),
        reply_to: None,
        tags: vec![("category".into(), "account_invite".into())],
    };
    match sender.send(message).await {
        Ok(email_id) => {
            tracing::info!(%email_id, to, "invitation email queued");
            true
        }
        Err(e) => {
            tracing::error!(error = %e, to, "invitation email failed");
            false
        }
    }
}

#[derive(Debug, Deserialize)]
struct RoleBody {
    role: Option<String>,
}

async fn set_role(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, user_id)): Path<(Uuid, String)>,
    body: Json<RoleBody>,
) -> Result<Json<Value>, ApiError> {
    ensure_same_account(&auth, id)?;
    auth.require(Capability::Members)?;
    let role = parse_role(body.0.role.as_deref())?;
    let caller = caller_role(&auth);
    let current = state
        .store
        .member(id, &user_id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    check_role_grant(caller, role)?;
    check_role_grant(caller, current.role())?;
    if current.role() == Role::Owner
        && role != Role::Owner
        && state.store.count_owners(id).await? <= 1
    {
        return Err(ApiError::validation("An account needs at least one owner."));
    }
    let member = state.store.set_member_role(id, &user_id, role).await?;
    audit(
        &state,
        &auth,
        "member.role_changed",
        &user_id,
        json!({ "email": member.email, "from": current.role, "to": member.role }),
    )
    .await?;
    Ok(Json(views::member(&member)))
}

async fn remove(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, user_id)): Path<(Uuid, String)>,
) -> Result<Json<Value>, ApiError> {
    ensure_same_account(&auth, id)?;
    auth.require(Capability::Members)?;
    let current = state
        .store
        .member(id, &user_id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    check_role_grant(caller_role(&auth), current.role())?;
    if current.role() == Role::Owner && state.store.count_owners(id).await? <= 1 {
        return Err(ApiError::validation("An account needs at least one owner."));
    }
    state.store.remove_member(id, &user_id).await?;
    audit(
        &state,
        &auth,
        "member.removed",
        &user_id,
        json!({ "email": current.email, "role": current.role }),
    )
    .await?;
    Ok(Json(views::deleted("member", user_id)))
}

async fn revoke_invite(
    State(state): State<AppState>,
    auth: Auth,
    Path((id, invite_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<Value>, ApiError> {
    ensure_same_account(&auth, id)?;
    auth.require(Capability::Members)?;
    state.store.delete_invite(id, invite_id).await?;
    audit(
        &state,
        &auth,
        "member.invite_revoked",
        &invite_id.to_string(),
        json!({}),
    )
    .await?;
    Ok(Json(views::deleted("invite", invite_id)))
}

/// The link target: a plain page that names the account and tells the
/// invitee to sign in with the invited address.
async fn invite_page(State(state): State<AppState>, Path(token): Path<String>) -> Response {
    let found = match state.store.invite_by_token_hash(&hash_token(&token)).await {
        Ok(Some(invite)) => state
            .store
            .account_by_id(invite.account_id)
            .await
            .ok()
            .map(|a| (invite, a)),
        _ => None,
    };
    let Some((invite, account)) = found else {
        return (StatusCode::NOT_FOUND, Html("<!doctype html><title>Invitation</title><h1>This invitation is not valid</h1><p>It may have expired or already been used.</p>".to_string())).into_response();
    };
    Html(format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>Invitation</title></head><body style=\"font:16px system-ui;max-width:32rem;margin:4rem auto\"><h1>Join {}</h1><p>You were invited as <strong>{}</strong>. Sign in to Scribase Mail with <strong>{}</strong> and the invitation is accepted automatically, or POST your session token to <code>/accounts/invites/&lt;token&gt;/accept</code>.</p></body></html>",
        escape(&account.name),
        escape(&invite.role),
        escape(&invite.email)
    ))
    .into_response()
}

/// Explicit acceptance with a session token. The signed-in email must be the
/// invited one.
async fn accept_invite(
    State(state): State<AppState>,
    user: UserAuth,
    Path(token): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let gone = || {
        ApiError::new(
            StatusCode::GONE,
            "invalid_invite",
            "This invitation is invalid, expired, or was already used.",
        )
    };
    let invite = state
        .store
        .invite_by_token_hash_any(&hash_token(&token))
        .await?
        .ok_or_else(gone)?;
    if !invite.email.eq_ignore_ascii_case(&user.email) {
        return Err(ApiError::forbidden(format!(
            "This invitation was sent to {}; you are signed in as {}.",
            invite.email, user.email
        )));
    }
    // Signing in already accepted it (see `UserAuth`): answer with the
    // membership instead of 410, so the link is safe to open twice.
    if invite.accepted_at.is_some() {
        let member = state
            .store
            .member(invite.account_id, &user.user_id)
            .await?
            .ok_or_else(gone)?;
        let mut out = views::member(&member);
        if let Some(obj) = out.as_object_mut() {
            obj.insert("account_id".into(), json!(member.account_id));
        }
        return Ok(Json(out));
    }
    let member = state
        .store
        .accept_invite(invite.id, &user.user_id, &user.email)
        .await?
        .ok_or_else(gone)?;
    state
        .store
        .audit(AuditRecord {
            account_id: invite.account_id,
            actor: &user.actor(),
            action: "member.joined",
            target_type: "member",
            target_id: Some(user.user_id.clone()),
            detail: json!({ "email": user.email, "role": member.role }),
        })
        .await?;
    let mut out = views::member(&member);
    if let Some(obj) = out.as_object_mut() {
        obj.insert("account_id".into(), json!(member.account_id));
    }
    Ok(Json(out))
}
