//! Built-in email copy for every Supabase action type, plus `{{var}}`
//! substitution for per-project overrides. Plain words, no emoji, HTML with
//! a text twin.

use std::collections::BTreeMap;

use crate::payload::ActionType;
use crate::projects::TemplateOverride;

/// Values available to templates. Keys are lowercase snake_case; Supabase's
/// Go-template names (`.ConfirmationURL`, `.Token`, ...) are aliased.
pub type Vars = BTreeMap<String, String>;

pub struct Rendered {
    pub subject: String,
    pub html: String,
    pub text: String,
}

/// What the built-in template needs to know beyond the variables.
pub struct Copy {
    subject: String,
    heading: String,
    lead: String,
    cta: &'static str,
}

/// Built-in copy. `to_current_address` is the email-change message that
/// goes to the address being replaced.
fn copy_for(action: ActionType, app: &str, vars: &Vars, to_current_address: bool) -> Copy {
    let v = |k: &str| vars.get(k).cloned().unwrap_or_default();
    let c = |subject: &str, heading: &str, lead: &str, cta: &'static str| Copy {
        subject: subject.replace("{app}", app),
        heading: heading.replace("{app}", app),
        lead: lead.replace("{app}", app),
        cta,
    };
    match action {
        ActionType::Signup => c(
            "Confirm your email for {app}",
            "Confirm your email",
            "Confirm this address to finish creating your {app} account.",
            "Confirm email",
        ),
        ActionType::Invite => c(
            "You are invited to {app}",
            "You are invited",
            "Accept the invitation to create your {app} account.",
            "Accept invitation",
        ),
        ActionType::MagicLink => c(
            "Sign in to {app}",
            "Sign in to {app}",
            "Use this link to sign in. It works once.",
            "Sign in",
        ),
        ActionType::Recovery => c(
            "Reset your {app} password",
            "Reset your password",
            "Use this link to choose a new password for {app}.",
            "Reset password",
        ),
        ActionType::EmailChange if to_current_address => Copy {
            subject: format!("Confirm your email change for {app}"),
            heading: "Confirm your email change".into(),
            lead: format!(
                "You asked to change your {app} email from {} to {}. Confirm from this address too.",
                v("email"),
                v("new_email")
            ),
            cta: "Confirm change",
        },
        ActionType::EmailChange => Copy {
            subject: format!("Confirm your new email for {app}"),
            heading: "Confirm your new email".into(),
            lead: format!("Confirm that {} is your new address for {app}.", v("new_email")),
            cta: "Confirm new email",
        },
        ActionType::Reauthentication => c(
            "Your {app} verification code",
            "Your verification code",
            "Enter this code in {app} to confirm it is you.",
            "",
        ),
        ActionType::EmailOtp => c(
            "Your {app} sign-in code",
            "Your sign-in code",
            "Enter this code in {app}.",
            "",
        ),
        ActionType::PasswordChanged => c(
            "Your {app} password was changed",
            "Password changed",
            "Your {app} password was just changed. If this was not you, reset your password now.",
            "",
        ),
        ActionType::EmailChanged => c(
            "Your {app} email was changed",
            "Email changed",
            "The sign-in email for your {app} account was changed. If this was not you, contact support.",
            "",
        ),
        ActionType::PhoneChanged => c(
            "Your {app} phone number was changed",
            "Phone number changed",
            "The phone number on your {app} account was changed. If this was not you, contact support.",
            "",
        ),
        ActionType::IdentityLinked => c(
            "A sign-in method was added to {app}",
            "Sign-in method added",
            "A new sign-in method was linked to your {app} account. If this was not you, contact support.",
            "",
        ),
        ActionType::IdentityUnlinked => c(
            "A sign-in method was removed from {app}",
            "Sign-in method removed",
            "A sign-in method was removed from your {app} account. If this was not you, contact support.",
            "",
        ),
        ActionType::MfaEnrolled => c(
            "Two-factor authentication enabled on {app}",
            "Two-factor authentication enabled",
            "A second factor was added to your {app} account. If this was not you, contact support.",
            "",
        ),
        ActionType::MfaUnenrolled => c(
            "Two-factor authentication removed from {app}",
            "Two-factor authentication removed",
            "A second factor was removed from your {app} account. If this was not you, contact support.",
            "",
        ),
        ActionType::Unknown if !v("token").is_empty() => c(
            "Your {app} code",
            "Your code",
            "Enter this code in {app}.",
            "",
        ),
        ActionType::Unknown => c(
            "A notice from {app}",
            "Account notice",
            "This is a notice about your {app} account.",
            "",
        ),
    }
}

/// Render the message for one recipient. `override_` wins field by field.
pub fn render(
    action: ActionType,
    app: &str,
    vars: &Vars,
    to_current_address: bool,
    override_: Option<&TemplateOverride>,
) -> Rendered {
    let copy = copy_for(action, app, vars, to_current_address);
    let link = vars.get("confirmation_url").filter(|s| !s.is_empty());
    let code = vars.get("token").filter(|s| !s.is_empty());
    let built_in_subject = copy.subject.clone();

    let subject = override_
        .and_then(|o| o.subject.as_deref())
        .map(|t| substitute(t, vars, false))
        .unwrap_or(built_in_subject);
    let html = override_
        .and_then(|o| o.html.as_deref())
        .map(|t| substitute(t, vars, true))
        .unwrap_or_else(|| built_in_html(&copy, link, code));
    let text = override_
        .and_then(|o| o.text.as_deref())
        .map(|t| substitute(t, vars, false))
        .unwrap_or_else(|| built_in_text(&copy, link, code));
    Rendered {
        subject,
        html,
        text,
    }
}

fn built_in_text(copy: &Copy, link: Option<&String>, code: Option<&String>) -> String {
    let mut out = format!("{}\n\n{}\n", copy.heading, copy.lead);
    if let Some(l) = link {
        out.push_str(&format!("\n{}: {l}\n", copy.cta));
        if let Some(c) = code {
            out.push_str(&format!("\nOr enter this code: {c}\n"));
        }
    } else if let Some(c) = code {
        out.push_str(&format!("\nYour code: {c}\n"));
    }
    out.push_str("\nIf you did not request this, you can ignore this email.\n");
    out
}

fn built_in_html(copy: &Copy, link: Option<&String>, code: Option<&String>) -> String {
    let mut body = String::new();
    if let Some(l) = link {
        let href = escape(l);
        body.push_str(&format!(
            "<p style=\"margin:0 0 24px\"><a href=\"{href}\" style=\"display:inline-block;padding:12px 20px;\
             background:#111111;color:#ffffff;text-decoration:none;border-radius:6px;font-weight:600\">{}</a></p>\n\
             <p style=\"margin:0;font-size:14px;color:#444444\">Or copy this link into your browser:<br>\
             <a href=\"{href}\" style=\"color:#111111;word-break:break-all\">{href}</a></p>\n",
            escape(copy.cta)
        ));
        if let Some(c) = code {
            body.push_str(&format!(
                "<p style=\"margin:24px 0 0;font-size:14px;color:#444444\">Or enter this code: \
                 <span style=\"font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;letter-spacing:3px\">{}</span></p>\n",
                escape(c)
            ));
        }
    } else if let Some(c) = code {
        body.push_str(&format!(
            "<p style=\"margin:0\"><span style=\"display:inline-block;padding:12px 20px;border:1px solid #cccccc;\
             border-radius:6px;font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;font-size:28px;\
             letter-spacing:6px\">{}</span></p>\n",
            escape(c)
        ));
    }
    format!(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <meta name=\"color-scheme\" content=\"light dark\">\n<title>{title}</title>\n</head>\n\
         <body style=\"margin:0;padding:32px 16px;background:#ffffff;color:#111111;\
         font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,Helvetica,Arial,sans-serif;\
         font-size:16px;line-height:1.5\">\n<main role=\"main\" style=\"max-width:480px;margin:0 auto\">\n\
         <h1 style=\"font-size:22px;font-weight:600;margin:0 0 16px\">{heading}</h1>\n\
         <p style=\"margin:0 0 24px\">{lead}</p>\n{body}\
         <p style=\"margin:24px 0 0;font-size:14px;color:#444444\">If you did not request this, you can ignore this email.</p>\n\
         </main>\n</body>\n</html>\n",
        title = escape(&copy.subject),
        heading = escape(&copy.heading),
        lead = escape(&copy.lead),
    )
}

/// Replace `{{name}}` / `{{ .GoName }}` with variables. Unknown names are
/// left in place. Values are HTML-escaped when `html` is set.
pub fn substitute(template: &str, vars: &Vars, html: bool) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find("}}") {
            Some(end) => {
                let raw = after[..end].trim().trim_start_matches('.');
                match lookup(vars, raw) {
                    Some(v) => out.push_str(&if html { escape(&v) } else { v }),
                    None => out.push_str(&rest[start..start + 2 + end + 2]),
                }
                rest = &after[end + 2..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

fn lookup(vars: &Vars, name: &str) -> Option<String> {
    let key = match name.to_ascii_lowercase().as_str() {
        "confirmationurl" | "confirmation_url" => "confirmation_url",
        "token" => "token",
        "tokenhash" | "token_hash" => "token_hash",
        "newtoken" | "new_token" | "token_new" => "new_token",
        "siteurl" | "site_url" => "site_url",
        "redirectto" | "redirect_to" => "redirect_to",
        "email" => "email",
        "newemail" | "new_email" => "new_email",
        "oldemail" | "old_email" => "old_email",
        "appname" | "app_name" => "app_name",
        "emailactiontype" | "email_action_type" => "email_action_type",
        other => other,
    }
    .to_string();
    vars.get(&key).cloned()
}

pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}
