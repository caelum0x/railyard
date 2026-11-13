//! Multi-tenant accounts: the tenant record, memberships + roles, invitations,
//! the audit log entry and the daily usage counters.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::types::Json;
use time::{Date, OffsetDateTime};
use uuid::Uuid;

/// The built-in account that owns pre-multi-tenant rows, internal senders
/// (`CoreSender::new`) and keys minted by the `create-key` CLI.
pub const SYSTEM_ACCOUNT_ID: Uuid = Uuid::from_u128(1);

/// `active` sends; `paused` and `suspended` reject new sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountStatus {
    Active,
    Paused,
    Suspended,
}

impl AccountStatus {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "active" => Some(Self::Active),
            "paused" => Some(Self::Paused),
            "suspended" => Some(Self::Suspended),
            _ => None,
        }
    }
}

/// Trust tier. New signups start in `sandbox` (team addresses only) and are
/// promoted to `standard` once a domain is verified and the first sends are
/// clean; `trusted` is operator-set (skips warm-up caps).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountTier {
    Sandbox,
    Standard,
    Trusted,
}

impl AccountTier {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "sandbox" => Some(Self::Sandbox),
            "standard" => Some(Self::Standard),
            "trusted" => Some(Self::Trusted),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sandbox => "sandbox",
            Self::Standard => "standard",
            Self::Trusted => "trusted",
        }
    }
}

/// Per-account overrides stored in `mail_accounts.limits` (operator-set).
/// Absent = the plan's value applies.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AccountLimits {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emails_per_day: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emails_per_month: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emails_per_hour: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_domains: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_webhooks: Option<i32>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Account {
    pub id: Uuid,
    pub name: String,
    pub plan: String,
    pub status: String,
    pub tier: String,
    pub limits: Json<Value>,
    pub paused_reason: Option<String>,
    pub paused_at: Option<OffsetDateTime>,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

impl Account {
    pub fn status(&self) -> AccountStatus {
        AccountStatus::parse(&self.status).unwrap_or(AccountStatus::Suspended)
    }

    pub fn tier(&self) -> AccountTier {
        AccountTier::parse(&self.tier).unwrap_or(AccountTier::Sandbox)
    }

    pub fn limits(&self) -> AccountLimits {
        serde_json::from_value(self.limits.0.clone()).unwrap_or_default()
    }
}

/// Membership roles, most to least privileged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Viewer,
    Developer,
    Admin,
    Owner,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Admin => "admin",
            Self::Developer => "developer",
            Self::Viewer => "viewer",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "owner" => Some(Self::Owner),
            "admin" => Some(Self::Admin),
            "developer" => Some(Self::Developer),
            "viewer" => Some(Self::Viewer),
            _ => None,
        }
    }

    /// Owner and admin manage keys, domains and members.
    pub fn can_manage(self) -> bool {
        self >= Self::Admin
    }

    /// Everyone but a viewer may send and manage webhooks.
    pub fn can_send(self) -> bool {
        self >= Self::Developer
    }
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct AccountMember {
    pub account_id: Uuid,
    pub user_id: String,
    pub email: String,
    pub role: String,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

impl AccountMember {
    pub fn role(&self) -> Role {
        Role::parse(&self.role).unwrap_or(Role::Viewer)
    }
}

/// An account together with the caller's role in it (`GET /accounts`).
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct AccountWithRole {
    pub id: Uuid,
    pub name: String,
    pub plan: String,
    pub status: String,
    pub tier: String,
    pub limits: Json<Value>,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
    pub role: String,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct AccountInvite {
    pub id: Uuid,
    pub account_id: Uuid,
    pub email: String,
    pub role: String,
    pub invited_by: String,
    pub expires_at: OffsetDateTime,
    pub accepted_at: Option<OffsetDateTime>,
    pub created_at: OffsetDateTime,
}

/// Who performed an audited action.
#[derive(Debug, Clone)]
pub struct Actor {
    /// `api_key`, `user` or `system`.
    pub kind: &'static str,
    pub id: String,
    /// Key name or user email, for human-readable logs.
    pub label: Option<String>,
}

impl Actor {
    pub fn system() -> Self {
        Self {
            kind: "system",
            id: "system".into(),
            label: None,
        }
    }
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct AuditEntry {
    pub id: Uuid,
    pub account_id: Uuid,
    pub actor_type: String,
    pub actor_id: String,
    pub actor_label: Option<String>,
    pub action: String,
    pub target_type: String,
    pub target_id: Option<String>,
    pub detail: Json<Value>,
    pub created_at: OffsetDateTime,
}

/// One day of counters for one account.
#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct UsageDay {
    pub day: Date,
    pub emails_sent: i64,
    pub emails_test: i64,
    pub recipients: i64,
}
