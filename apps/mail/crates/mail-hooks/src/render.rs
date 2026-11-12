//! From a verified hook payload to the message(s) to send: which address,
//! which token pair, which verify link.

use mail_types::OutgoingEmail;

use crate::error::{HookError, Result};
use crate::payload::{ActionType, HookPayload};
use crate::projects::Project;
use crate::templates::{self, Vars};

/// One message the hook call produces.
pub struct Planned {
    pub recipient: String,
    pub email: OutgoingEmail,
}

/// Build the verify link exactly as Supabase documents it:
/// `{site_url}/auth/v1/verify?token={token_hash}&type={type}&redirect_to={redirect_to}`.
pub fn verify_link(site_url: &str, token_hash: &str, action_type: &str, redirect_to: &str) -> String {
    let base = site_url.trim().trim_end_matches('/');
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    query.append_pair("token", token_hash);
    query.append_pair("type", action_type);
    query.append_pair("redirect_to", redirect_to);
    format!("{base}/auth/v1/verify?{}", query.finish())
}

/// Decide recipients + tokens and render every message.
pub fn plan(project: &Project, payload: &HookPayload) -> Result<Vec<Planned>> {
    let data = &payload.email_data;
    let action_raw = data.email_action_type.trim();
    let action = ActionType::parse(action_raw);
    let site_url = project
        .site_url
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(data.site_url.as_str())
        .to_string();
    if action.has_link() && site_url.trim().is_empty() {
        return Err(HookError::Unprocessable(
            "email_data.site_url is empty and the project has no site_url override".into(),
        ));
    }
    let current = payload.user.email.trim().to_string();
    let new_email = payload
        .user
        .new_email
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let base_vars = |recipient: &str| {
        let mut v = Vars::new();
        v.insert("email".into(), current.clone());
        v.insert("new_email".into(), new_email.clone().unwrap_or_default());
        v.insert("old_email".into(), data.old_email.clone());
        v.insert("site_url".into(), site_url.clone());
        v.insert("redirect_to".into(), data.redirect_to.clone());
        v.insert("app_name".into(), project.app_name.clone());
        v.insert("email_action_type".into(), action_raw.to_string());
        v.insert("recipient".into(), recipient.to_string());
        v
    };

    let mut plans = Vec::new();
    let mut push = |recipient: String, token: &str, token_hash: &str, to_current: bool| {
        let mut vars = base_vars(&recipient);
        vars.insert("token".into(), token.to_string());
        vars.insert("token_hash".into(), token_hash.to_string());
        vars.insert("new_token".into(), data.token_new.clone());
        if action.has_link() {
            let link = verify_link(&site_url, token_hash, action_raw, &data.redirect_to);
            vars.insert("confirmation_url".into(), link);
        }
        let rendered = templates::render(
            action,
            &project.app_name,
            &vars,
            to_current,
            project.template_for(action_raw).as_ref(),
        );
        plans.push(Planned {
            email: OutgoingEmail {
                from: project.from_address.clone(),
                to: vec![recipient.clone()],
                subject: rendered.subject,
                html: Some(rendered.html),
                text: Some(rendered.text),
                reply_to: None,
                tags: vec![
                    ("source".into(), "supabase_hook".into()),
                    ("email_action_type".into(), tag_safe(action_raw)),
                ],
            },
            recipient,
        });
    };

    if action == ActionType::EmailChange {
        let has_primary = !data.token_hash.trim().is_empty();
        let has_new = !data.token_hash_new.trim().is_empty();
        match (has_primary, has_new, new_email.clone()) {
            // Secure email change: both addresses confirm. Field names are
            // crossed on purpose (documented backward compatibility).
            (true, true, Some(new)) => {
                require(&current, "user.email")?;
                push(current.clone(), &data.token, &data.token_hash_new, true);
                push(new, &data.token_new, &data.token_hash, false);
            }
            (true, true, None) => {
                require(&current, "user.email")?;
                push(current.clone(), &data.token, &data.token_hash_new, true);
            }
            (_, _, new) => {
                let recipient = new.unwrap_or_else(|| current.clone());
                require(&recipient, "user.new_email")?;
                let (tok, hash) = if has_primary {
                    (data.token.as_str(), data.token_hash.as_str())
                } else {
                    (data.token_new.as_str(), data.token_hash_new.as_str())
                };
                push(recipient, tok, hash, false);
            }
        }
    } else {
        require(&current, "user.email")?;
        push(current.clone(), &data.token, &data.token_hash, false);
    }
    Ok(plans)
}

fn require(value: &str, field: &str) -> Result<()> {
    if value.trim().is_empty() {
        return Err(HookError::Unprocessable(format!("{field} is empty")));
    }
    Ok(())
}

/// Tags must be ASCII letters, digits, `_` or `-`.
fn tag_safe(s: &str) -> String {
    let cleaned: String = s
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .take(256)
        .collect();
    if cleaned.is_empty() {
        "unknown".into()
    } else {
        cleaned
    }
}
