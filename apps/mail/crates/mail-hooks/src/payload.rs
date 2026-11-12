//! The Send Email Hook request body, per Supabase's public docs
//! (supabase.com/docs/guides/auth/auth-hooks/send-email-hook).

use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub struct HookPayload {
    pub user: HookUser,
    pub email_data: EmailData,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct HookUser {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub email: String,
    /// Present during an email change to the new address.
    #[serde(default)]
    pub new_email: Option<String>,
    #[serde(default)]
    pub user_metadata: serde_json::Value,
    #[serde(default)]
    pub app_metadata: serde_json::Value,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct EmailData {
    #[serde(default)]
    pub token: String,
    #[serde(default)]
    pub token_hash: String,
    #[serde(default)]
    pub redirect_to: String,
    #[serde(default)]
    pub email_action_type: String,
    #[serde(default)]
    pub site_url: String,
    #[serde(default)]
    pub token_new: String,
    #[serde(default)]
    pub token_hash_new: String,
    #[serde(default)]
    pub old_email: String,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub factor_type: String,
}

/// The action types with a dedicated template. Anything else gets the
/// generic notice template.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionType {
    Signup,
    Invite,
    MagicLink,
    Recovery,
    EmailChange,
    Reauthentication,
    /// `email` (email OTP), per the docs' action list.
    EmailOtp,
    PasswordChanged,
    EmailChanged,
    PhoneChanged,
    IdentityLinked,
    IdentityUnlinked,
    MfaEnrolled,
    MfaUnenrolled,
    Unknown,
}

impl ActionType {
    pub fn parse(s: &str) -> Self {
        match s.trim() {
            "signup" => Self::Signup,
            "invite" => Self::Invite,
            "magiclink" => Self::MagicLink,
            "recovery" => Self::Recovery,
            "email_change" => Self::EmailChange,
            "reauthentication" => Self::Reauthentication,
            "email" => Self::EmailOtp,
            "password_changed_notification" => Self::PasswordChanged,
            "email_changed_notification" => Self::EmailChanged,
            "phone_changed_notification" => Self::PhoneChanged,
            "identity_linked_notification" => Self::IdentityLinked,
            "identity_unlinked_notification" => Self::IdentityUnlinked,
            "mfa_factor_enrolled_notification" => Self::MfaEnrolled,
            "mfa_factor_unenrolled_notification" => Self::MfaUnenrolled,
            _ => Self::Unknown,
        }
    }

    /// Does this action carry a verify link?
    pub fn has_link(self) -> bool {
        matches!(
            self,
            Self::Signup | Self::Invite | Self::MagicLink | Self::Recovery | Self::EmailChange
        )
    }

    /// All types that have a built-in template (for previews).
    pub const ALL: &'static [&'static str] = &[
        "signup",
        "invite",
        "magiclink",
        "recovery",
        "email_change",
        "reauthentication",
        "email",
        "password_changed_notification",
        "email_changed_notification",
        "phone_changed_notification",
        "identity_linked_notification",
        "identity_unlinked_notification",
        "mfa_factor_enrolled_notification",
        "mfa_factor_unenrolled_notification",
    ];
}
