//! Email copy. Plain language, no emoji, accessible HTML with a text twin.

use crate::token_store::Purpose;

pub struct TemplateInput<'a> {
    pub app_name: &'a str,
    pub purpose: Purpose,
    pub link: Option<&'a str>,
    pub code: Option<&'a str>,
    pub ttl_minutes: u64,
    /// Project-level subject override; `{app}` is replaced with the app name.
    pub subject_override: Option<&'a str>,
}

pub struct Rendered {
    pub subject: String,
    pub html: String,
    pub text: String,
}

struct Copy {
    subject: &'static str,
    heading: &'static str,
    lead: &'static str,
    cta: &'static str,
}

fn copy_for(purpose: Purpose) -> Copy {
    match purpose {
        Purpose::MagicLink => Copy {
            subject: "Sign in to {app}",
            heading: "Sign in to {app}",
            lead: "Use this link to sign in. It works once.",
            cta: "Sign in",
        },
        Purpose::Otp => Copy {
            subject: "Your {app} sign-in code",
            heading: "Your sign-in code",
            lead: "Enter this code in {app}.",
            cta: "",
        },
        Purpose::EmailVerify => Copy {
            subject: "Confirm your email for {app}",
            heading: "Confirm your email",
            lead: "Confirm this address to finish setting up {app}.",
            cta: "Confirm email",
        },
        Purpose::PasswordReset => Copy {
            subject: "Reset your {app} password",
            heading: "Reset your password",
            lead: "Use this link to choose a new password for {app}.",
            cta: "Reset password",
        },
    }
}

pub fn render(input: &TemplateInput<'_>) -> Rendered {
    let copy = copy_for(input.purpose);
    let app = input.app_name;
    let subject = input
        .subject_override
        .unwrap_or(copy.subject)
        .replace("{app}", app);
    let heading = copy.heading.replace("{app}", app);
    let lead = copy.lead.replace("{app}", app);
    let expiry = format!(
        "This {} expires in {} minutes. If you did not request it, you can ignore this email.",
        if input.code.is_some() { "code" } else { "link" },
        input.ttl_minutes
    );

    let body_html = match (input.code, input.link) {
        (Some(code), _) => code_block_html(code),
        (None, Some(link)) => link_block_html(link, copy.cta),
        (None, None) => String::new(),
    };
    let body_text = match (input.code, input.link) {
        (Some(code), _) => format!("Your code: {code}"),
        (None, Some(link)) => format!("{}: {link}", copy.cta),
        (None, None) => String::new(),
    };

    Rendered {
        html: page_html(&subject, &heading, &lead, &body_html, &expiry),
        text: format!("{heading}\n\n{lead}\n\n{body_text}\n\n{expiry}\n"),
        subject,
    }
}

fn page_html(title: &str, heading: &str, lead: &str, body: &str, expiry: &str) -> String {
    format!(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <meta name=\"color-scheme\" content=\"light dark\">\n<title>{title}</title>\n</head>\n\
         <body style=\"margin:0;padding:32px 16px;background:#ffffff;color:#111111;\
         font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,Helvetica,Arial,sans-serif;\
         font-size:16px;line-height:1.5\">\n\
         <main role=\"main\" style=\"max-width:480px;margin:0 auto\">\n\
         <h1 style=\"font-size:22px;font-weight:600;margin:0 0 16px\">{heading}</h1>\n\
         <p style=\"margin:0 0 24px\">{lead}</p>\n{body}\
         <p style=\"margin:24px 0 0;font-size:14px;color:#444444\">{expiry}</p>\n\
         </main>\n</body>\n</html>\n",
        title = escape(title),
        heading = escape(heading),
        lead = escape(lead),
        expiry = escape(expiry),
    )
}

fn link_block_html(link: &str, cta: &str) -> String {
    let href = escape(link);
    format!(
        "<p style=\"margin:0 0 24px\"><a href=\"{href}\" style=\"display:inline-block;padding:12px 20px;\
         background:#111111;color:#ffffff;text-decoration:none;border-radius:6px;font-weight:600\">{cta}</a></p>\n\
         <p style=\"margin:0;font-size:14px;color:#444444\">Or copy this link into your browser:<br>\
         <a href=\"{href}\" style=\"color:#111111;word-break:break-all\">{href}</a></p>\n",
        cta = escape(cta),
    )
}

fn code_block_html(code: &str) -> String {
    let code = escape(code);
    let spaced: String = code
        .chars()
        .map(|c| format!("{c} "))
        .collect::<String>()
        .trim_end()
        .to_string();
    format!(
        "<p style=\"margin:0\" aria-label=\"Code {spaced}\">\
         <span style=\"display:inline-block;padding:12px 20px;border:1px solid #cccccc;border-radius:6px;\
         font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;font-size:28px;letter-spacing:6px\">{code}</span></p>\n"
    )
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
