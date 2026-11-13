//! Accounts, memberships and invitations.

use time::OffsetDateTime;
use uuid::Uuid;

use super::PgStore;
use crate::account::{Account, AccountInvite, AccountMember, AccountWithRole, Role};
use crate::error::{CoreError, Result};

pub(crate) const ACCOUNT_COLS: &str =
    "id, name, plan, status, tier, limits, paused_reason, paused_at, created_at, updated_at";
const MEMBER_COLS: &str = "account_id, user_id, email, role, created_at, updated_at";
const INVITE_COLS: &str =
    "id, account_id, email, role, invited_by, expires_at, accepted_at, created_at";

/// Everything needed to create an invitation.
pub struct NewInvite<'a> {
    pub account_id: Uuid,
    pub email: &'a str,
    pub role: Role,
    pub token_hash: &'a str,
    pub invited_by: &'a str,
    pub expires_at: OffsetDateTime,
}

impl PgStore {
    /// Create an account and make `(user_id, email)` its owner, atomically.
    pub async fn create_account(
        &self,
        name: &str,
        plan: &str,
        owner_user_id: &str,
        owner_email: &str,
    ) -> Result<Account> {
        let mut tx = self.pool.begin().await?;
        let sql = format!(
            "INSERT INTO mail_accounts (id, name, plan) VALUES ($1, $2, $3) RETURNING {ACCOUNT_COLS}"
        );
        let account = sqlx::query_as::<_, Account>(&sql)
            .bind(Uuid::new_v4())
            .bind(name)
            .bind(plan)
            .fetch_one(&mut *tx)
            .await?;
        sqlx::query(
            "INSERT INTO mail_account_members (account_id, user_id, email, role) VALUES ($1, $2, $3, 'owner')",
        )
        .bind(account.id)
        .bind(owner_user_id)
        .bind(owner_email)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(account)
    }

    pub async fn account_by_id(&self, id: Uuid) -> Result<Account> {
        let sql = format!("SELECT {ACCOUNT_COLS} FROM mail_accounts WHERE id = $1");
        sqlx::query_as::<_, Account>(&sql)
            .bind(id)
            .fetch_one(&self.pool)
            .await
            .map_err(|e| CoreError::from_sqlx("account", e))
    }

    pub async fn rename_account(&self, id: Uuid, name: &str) -> Result<Account> {
        let sql = format!(
            "UPDATE mail_accounts SET name = $2, updated_at = now() WHERE id = $1 RETURNING {ACCOUNT_COLS}"
        );
        sqlx::query_as::<_, Account>(&sql)
            .bind(id)
            .bind(name)
            .fetch_one(&self.pool)
            .await
            .map_err(|e| CoreError::from_sqlx("account", e))
    }

    /// Operator-level change (billing agent / kill switch). Pausing records
    /// the reason; resuming clears it.
    pub async fn set_account_status(&self, id: Uuid, status: &str) -> Result<Account> {
        self.set_account_status_with_reason(id, status, None).await
    }

    pub async fn set_account_status_with_reason(
        &self,
        id: Uuid,
        status: &str,
        reason: Option<&str>,
    ) -> Result<Account> {
        let sql = format!(
            "UPDATE mail_accounts SET status = $2,
                paused_reason = CASE WHEN $2 = 'active' THEN NULL ELSE COALESCE($3, paused_reason) END,
                paused_at = CASE WHEN $2 = 'active' THEN NULL ELSE COALESCE(paused_at, now()) END,
                updated_at = now()
             WHERE id = $1 RETURNING {ACCOUNT_COLS}"
        );
        sqlx::query_as::<_, Account>(&sql)
            .bind(id)
            .bind(status)
            .bind(reason)
            .fetch_one(&self.pool)
            .await
            .map_err(|e| CoreError::from_sqlx("account", e))
    }

    pub async fn set_account_tier(&self, id: Uuid, tier: &str) -> Result<Account> {
        let sql = format!(
            "UPDATE mail_accounts SET tier = $2, tier_changed_at = now(), updated_at = now()
             WHERE id = $1 RETURNING {ACCOUNT_COLS}"
        );
        sqlx::query_as::<_, Account>(&sql)
            .bind(id)
            .bind(tier)
            .fetch_one(&self.pool)
            .await
            .map_err(|e| CoreError::from_sqlx("account", e))
    }

    /// Accounts in a status (operator review list), newest first.
    pub async fn list_accounts_by_status(&self, status: &str, limit: i64) -> Result<Vec<Account>> {
        let sql = format!(
            "SELECT {ACCOUNT_COLS} FROM mail_accounts WHERE status = $1 ORDER BY updated_at DESC LIMIT $2"
        );
        Ok(sqlx::query_as::<_, Account>(&sql)
            .bind(status)
            .bind(limit)
            .fetch_all(&self.pool)
            .await?)
    }

    /// Accounts the user belongs to, with their role.
    pub async fn accounts_for_user(&self, user_id: &str) -> Result<Vec<AccountWithRole>> {
        Ok(sqlx::query_as::<_, AccountWithRole>(
            "SELECT a.id, a.name, a.plan, a.status, a.tier, a.limits, a.created_at, a.updated_at, m.role
             FROM mail_account_members m JOIN mail_accounts a ON a.id = m.account_id
             WHERE m.user_id = $1 ORDER BY a.created_at",
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn member(&self, account_id: Uuid, user_id: &str) -> Result<Option<AccountMember>> {
        let sql = format!(
            "SELECT {MEMBER_COLS} FROM mail_account_members WHERE account_id = $1 AND user_id = $2"
        );
        Ok(sqlx::query_as::<_, AccountMember>(&sql)
            .bind(account_id)
            .bind(user_id)
            .fetch_optional(&self.pool)
            .await?)
    }

    pub async fn list_members(&self, account_id: Uuid) -> Result<Vec<AccountMember>> {
        let sql = format!(
            "SELECT {MEMBER_COLS} FROM mail_account_members WHERE account_id = $1 ORDER BY created_at"
        );
        Ok(sqlx::query_as::<_, AccountMember>(&sql)
            .bind(account_id)
            .fetch_all(&self.pool)
            .await?)
    }

    pub async fn upsert_member(
        &self,
        account_id: Uuid,
        user_id: &str,
        email: &str,
        role: Role,
    ) -> Result<AccountMember> {
        let sql = format!(
            "INSERT INTO mail_account_members (account_id, user_id, email, role) VALUES ($1, $2, $3, $4)
             ON CONFLICT (account_id, user_id) DO UPDATE SET role = EXCLUDED.role, email = EXCLUDED.email,
                updated_at = now()
             RETURNING {MEMBER_COLS}"
        );
        Ok(sqlx::query_as::<_, AccountMember>(&sql)
            .bind(account_id)
            .bind(user_id)
            .bind(email)
            .bind(role.as_str())
            .fetch_one(&self.pool)
            .await?)
    }

    pub async fn set_member_role(
        &self,
        account_id: Uuid,
        user_id: &str,
        role: Role,
    ) -> Result<AccountMember> {
        let sql = format!(
            "UPDATE mail_account_members SET role = $3, updated_at = now()
             WHERE account_id = $1 AND user_id = $2 RETURNING {MEMBER_COLS}"
        );
        sqlx::query_as::<_, AccountMember>(&sql)
            .bind(account_id)
            .bind(user_id)
            .bind(role.as_str())
            .fetch_one(&self.pool)
            .await
            .map_err(|e| CoreError::from_sqlx("member", e))
    }

    pub async fn remove_member(&self, account_id: Uuid, user_id: &str) -> Result<()> {
        let done =
            sqlx::query("DELETE FROM mail_account_members WHERE account_id = $1 AND user_id = $2")
                .bind(account_id)
                .bind(user_id)
                .execute(&self.pool)
                .await?;
        if done.rows_affected() == 0 {
            return Err(CoreError::NotFound { kind: "member" });
        }
        Ok(())
    }

    pub async fn count_owners(&self, account_id: Uuid) -> Result<i64> {
        let (n,): (i64,) = sqlx::query_as(
            "SELECT count(*) FROM mail_account_members WHERE account_id = $1 AND role = 'owner'",
        )
        .bind(account_id)
        .fetch_one(&self.pool)
        .await?;
        Ok(n)
    }

    /// Create (or replace the pending) invitation for an address.
    pub async fn insert_invite(&self, row: NewInvite<'_>) -> Result<AccountInvite> {
        sqlx::query(
            "DELETE FROM mail_account_invites WHERE account_id = $1 AND lower(email) = lower($2) AND accepted_at IS NULL",
        )
        .bind(row.account_id)
        .bind(row.email)
        .execute(&self.pool)
        .await?;
        let sql = format!(
            "INSERT INTO mail_account_invites (id, account_id, email, role, token_hash, invited_by, expires_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING {INVITE_COLS}"
        );
        Ok(sqlx::query_as::<_, AccountInvite>(&sql)
            .bind(Uuid::new_v4())
            .bind(row.account_id)
            .bind(row.email)
            .bind(row.role.as_str())
            .bind(row.token_hash)
            .bind(row.invited_by)
            .bind(row.expires_at)
            .fetch_one(&self.pool)
            .await?)
    }

    pub async fn list_pending_invites(&self, account_id: Uuid) -> Result<Vec<AccountInvite>> {
        let sql = format!(
            "SELECT {INVITE_COLS} FROM mail_account_invites
             WHERE account_id = $1 AND accepted_at IS NULL AND expires_at > now() ORDER BY created_at"
        );
        Ok(sqlx::query_as::<_, AccountInvite>(&sql)
            .bind(account_id)
            .fetch_all(&self.pool)
            .await?)
    }

    /// A live (unaccepted, unexpired) invite by its token hash.
    pub async fn invite_by_token_hash(&self, token_hash: &str) -> Result<Option<AccountInvite>> {
        let sql = format!(
            "SELECT {INVITE_COLS} FROM mail_account_invites
             WHERE token_hash = $1 AND accepted_at IS NULL AND expires_at > now()"
        );
        Ok(sqlx::query_as::<_, AccountInvite>(&sql)
            .bind(token_hash)
            .fetch_optional(&self.pool)
            .await?)
    }

    /// The invite behind a token whether or not it was already accepted
    /// (login auto-accepts, so an explicit accept may arrive second).
    pub async fn invite_by_token_hash_any(
        &self,
        token_hash: &str,
    ) -> Result<Option<AccountInvite>> {
        let sql = format!("SELECT {INVITE_COLS} FROM mail_account_invites WHERE token_hash = $1");
        Ok(sqlx::query_as::<_, AccountInvite>(&sql)
            .bind(token_hash)
            .fetch_optional(&self.pool)
            .await?)
    }

    /// Live invites addressed to `email` (auto-join on first login).
    pub async fn pending_invites_for_email(&self, email: &str) -> Result<Vec<AccountInvite>> {
        let sql = format!(
            "SELECT {INVITE_COLS} FROM mail_account_invites
             WHERE lower(email) = lower($1) AND accepted_at IS NULL AND expires_at > now()"
        );
        Ok(sqlx::query_as::<_, AccountInvite>(&sql)
            .bind(email)
            .fetch_all(&self.pool)
            .await?)
    }

    /// Mark an invite accepted and add the member, atomically. Returns the
    /// membership; `None` when the invite was already consumed.
    pub async fn accept_invite(
        &self,
        invite_id: Uuid,
        user_id: &str,
        email: &str,
    ) -> Result<Option<AccountMember>> {
        let mut tx = self.pool.begin().await?;
        let sql = format!(
            "UPDATE mail_account_invites SET accepted_at = now()
             WHERE id = $1 AND accepted_at IS NULL AND expires_at > now() RETURNING {INVITE_COLS}"
        );
        let Some(invite) = sqlx::query_as::<_, AccountInvite>(&sql)
            .bind(invite_id)
            .fetch_optional(&mut *tx)
            .await?
        else {
            return Ok(None);
        };
        let sql = format!(
            "INSERT INTO mail_account_members (account_id, user_id, email, role) VALUES ($1, $2, $3, $4)
             ON CONFLICT (account_id, user_id) DO UPDATE SET role = EXCLUDED.role, updated_at = now()
             RETURNING {MEMBER_COLS}"
        );
        let member = sqlx::query_as::<_, AccountMember>(&sql)
            .bind(invite.account_id)
            .bind(user_id)
            .bind(email)
            .bind(&invite.role)
            .fetch_one(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(Some(member))
    }

    pub async fn delete_invite(&self, account_id: Uuid, id: Uuid) -> Result<()> {
        let done = sqlx::query(
            "DELETE FROM mail_account_invites WHERE id = $1 AND account_id = $2 AND accepted_at IS NULL",
        )
        .bind(id)
        .bind(account_id)
        .execute(&self.pool)
        .await?;
        if done.rows_affected() == 0 {
            return Err(CoreError::NotFound { kind: "invite" });
        }
        Ok(())
    }
}
