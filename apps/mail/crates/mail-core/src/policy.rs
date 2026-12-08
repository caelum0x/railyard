//! The send policy every entry point (JSON API, SMTP submission, Supabase
//! hook, internal senders) passes before a message is queued: account state,
//! plan quotas (with metered overage), hourly volume, sandbox recipients,
//! per-domain warm-up caps, message size and the content filter.

use time::OffsetDateTime;
use uuid::Uuid;

use crate::account::{Account, AccountStatus, AccountTier, Actor};
use crate::config::CoreConfig;
use crate::content::{self, ContentInput, DblChecker};
use crate::enqueue::Caller;
use crate::error::{CoreError, Result};
use crate::model::{Attachment, Domain};
use crate::plan::{current_period, EffectiveLimits};
use crate::store::{AuditRecord, PgStore};

/// What the policy needs to know about one outgoing message.
pub struct SendInput<'a> {
    pub from_header: &'a str,
    pub from_domain: &'a str,
    pub domain: Option<&'a Domain>,
    pub rcpts: &'a [String],
    pub subject: &'a str,
    pub html: Option<&'a str>,
    pub text: Option<&'a str>,
    pub attachments: &'a [Attachment],
    pub raw: Option<&'a [u8]>,
    /// Approximate wire size (attachments base64 + bodies, or raw length).
    pub size_bytes: usize,
}

/// Run every gate; returns the account when the message may be queued.
pub async fn enforce(
    store: &PgStore,
    cfg: &CoreConfig,
    caller: &Caller,
    input: &SendInput<'_>,
) -> Result<Account> {
    let account = store.account_by_id(caller.account_id).await?;
    check_status(&account)?;
    let limits = store
        .plan_for_account(&account)
        .await?
        .effective(&account.limits());
    check_size(&limits, input.size_bytes)?;

    let trusted = store.verified_domain_names(account.id).await?;
    content::scan(
        &ContentInput {
            from_header: input.from_header,
            from_domain: input.from_domain,
            subject: input.subject,
            html: input.html,
            text: input.text,
            attachments: input.attachments,
            raw: input.raw,
            trusted_domains: &trusted,
        },
        DblChecker::global(cfg.url_blocklist_zone.as_deref()),
    )
    .await?;

    if caller.test {
        // Simulated delivery: nothing leaves, nothing is metered.
        return Ok(account);
    }
    check_quotas(store, cfg, &account, &limits).await?;
    let account = check_sandbox(store, cfg, account, input.rcpts).await?;
    check_warmup(store, cfg, &account, input.domain).await?;
    Ok(account)
}

fn check_status(account: &Account) -> Result<()> {
    match account.status() {
        AccountStatus::Active => Ok(()),
        status => {
            let mut msg = format!("This account is {}. Sending is disabled.", account.status);
            if let Some(reason) = &account.paused_reason {
                msg.push_str(&format!(" Reason: {reason}"));
            }
            let _ = status;
            Err(CoreError::AccountInactive(msg))
        }
    }
}

fn check_size(limits: &EffectiveLimits, size: usize) -> Result<()> {
    match limits.max_message_bytes {
        Some(max) if size as i64 > max => Err(CoreError::validation(format!(
            "The message is {} bytes; the {} plan allows {} bytes per message.",
            size, limits.plan_name, max
        ))),
        _ => Ok(()),
    }
}

fn fmt_n(n: i64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Monthly / daily / hourly caps. A metered plan keeps sending past the
/// monthly allowance (overage is reported to billing); daily and hourly caps
/// always hold.
async fn check_quotas(
    store: &PgStore,
    cfg: &CoreConfig,
    account: &Account,
    limits: &EffectiveLimits,
) -> Result<()> {
    let needs_usage = limits.emails_per_day.is_some() || limits.emails_per_month.is_some();
    if needs_usage {
        let (today, month) = store.usage_today_and_month(account.id).await?;
        if let Some(cap) = limits.emails_per_month {
            if month >= cap && !limits.overage_allowed {
                let (_, reset) = current_period(OffsetDateTime::now_utc());
                return Err(CoreError::QuotaExceeded(format!(
                    "Monthly limit of {} emails on the {} plan reached ({} sent this month). Resets {}. Upgrade: {}",
                    fmt_n(cap),
                    limits.plan_name,
                    fmt_n(month),
                    crate::timefmt::rfc3339(reset),
                    cfg.upgrade_url
                )));
            }
        }
        if let Some(cap) = limits.emails_per_day {
            if today >= cap {
                return Err(CoreError::QuotaExceeded(format!(
                    "Daily limit of {} emails on the {} plan reached ({} sent today, UTC). Upgrade: {}",
                    fmt_n(cap),
                    limits.plan_name,
                    fmt_n(today),
                    cfg.upgrade_url
                )));
            }
        }
    }
    if let Some(cap) = limits.emails_per_hour {
        let hour = store.emails_last_hour(account.id).await?;
        if hour >= cap {
            return Err(CoreError::QuotaExceeded(format!(
                "Hourly limit of {} emails on the {} plan reached. Slow down or upgrade: {}",
                fmt_n(cap),
                limits.plan_name,
                cfg.upgrade_url
            )));
        }
    }
    if limits.requires_prepaid_balance {
        // Cheap, non-mutating pre-check before the content scan and
        // suppression lookups: the real atomic debit (at the exact
        // recipient count, after suppressions are filtered out) happens in
        // `enqueue::charge_prepaid_balance`.
        let balance = store.credit_balance_millicents(account.id).await?;
        if balance <= 0 {
            return Err(CoreError::QuotaExceeded(format!(
                "No send credits left on the {} plan (balance $0.00). Buy more send credits to keep sending: {}",
                limits.plan_name, cfg.upgrade_url
            )));
        }
    }
    Ok(())
}

/// Debits the pay-as-you-go balance for `recipients` emails, atomically.
/// A no-op for every plan but the one with [`EffectiveLimits::requires_prepaid_balance`]
/// set, and for test-mode sends (nothing was metered, see [`enforce`]).
///
/// # Errors
/// [`CoreError::QuotaExceeded`] when the balance does not cover this send;
/// nothing is charged in that case.
pub async fn charge_prepaid_balance(
    store: &PgStore,
    cfg: &CoreConfig,
    account_id: Uuid,
    recipients: i64,
) -> Result<()> {
    if recipients <= 0 {
        return Ok(());
    }
    let account = store.account_by_id(account_id).await?;
    let limits = store
        .plan_for_account(&account)
        .await?
        .effective(&account.limits());
    if !limits.requires_prepaid_balance {
        return Ok(());
    }
    let cost_millicents = recipients * i64::from(limits.overage_cents_per_1000);
    if store.consume_credits(account_id, cost_millicents).await? {
        return Ok(());
    }
    let balance = store.credit_balance_millicents(account_id).await?;
    Err(CoreError::QuotaExceeded(format!(
        "Not enough send credits: this send needs {} but the balance is {}. Buy more: {}",
        display_millicents(cost_millicents),
        display_millicents(balance),
        cfg.upgrade_url
    )))
}

/// `$X.XXXXX` from millicents (1 millicent = $0.00001), trimmed of trailing
/// zeros past the cent but never below two decimal places.
fn display_millicents(millicents: i64) -> String {
    let cents = millicents as f64 / 1000.0;
    let dollars = cents / 100.0;
    let mut s = format!("${dollars:.5}");
    while s.ends_with('0') && !s.ends_with(".00") {
        s.pop();
    }
    s
}

/// Sandbox accounts may only write to their own team. The gate lifts itself
/// once a domain is verified and the first sends were clean.
async fn check_sandbox(
    store: &PgStore,
    cfg: &CoreConfig,
    account: Account,
    rcpts: &[String],
) -> Result<Account> {
    if !cfg.abuse.sandbox_enabled || account.tier() != AccountTier::Sandbox {
        return Ok(account);
    }
    let members = store.member_emails(account.id).await?;
    let stranger = rcpts
        .iter()
        .find(|r| !members.contains(&r.trim().to_ascii_lowercase()));
    let Some(stranger) = stranger else {
        return Ok(account);
    };
    if let Some(promoted) = try_graduate(store, cfg, &account).await? {
        return Ok(promoted);
    }
    Err(CoreError::Sandboxed(format!(
        "This account is in the sandbox tier: it can only send to its own team members, not to `{stranger}`. \
         Verify a sending domain and send {} test messages to your team to unlock sending to anyone.",
        cfg.abuse.sandbox_graduation_sends
    )))
}

/// Promote a sandbox account when it has a verified domain, enough real
/// sends, and no bounce or complaint on record.
pub async fn try_graduate(
    store: &PgStore,
    cfg: &CoreConfig,
    account: &Account,
) -> Result<Option<Account>> {
    if store.count_verified_domains(account.id).await? == 0 {
        return Ok(None);
    }
    let stats = store.reputation(account.id, 24 * 30).await?;
    let clean = stats.bounced == 0 && stats.complained == 0;
    if stats.total < cfg.abuse.sandbox_graduation_sends || !clean {
        return Ok(None);
    }
    let promoted = store
        .set_account_tier(account.id, AccountTier::Standard.as_str())
        .await?;
    store
        .audit(AuditRecord {
            account_id: account.id,
            actor: &Actor::system(),
            action: "account.tier_changed",
            target_type: "account",
            target_id: Some(account.id.to_string()),
            detail: serde_json::json!({ "from": "sandbox", "to": "standard", "sends": stats.total }),
        })
        .await?;
    tracing::info!(account = %account.id, sends = stats.total, "sandbox account graduated to standard");
    Ok(Some(promoted))
}

/// Daily cap ramp for a freshly verified domain.
async fn check_warmup(
    store: &PgStore,
    cfg: &CoreConfig,
    account: &Account,
    domain: Option<&Domain>,
) -> Result<()> {
    let caps = &cfg.abuse.warmup_daily_caps;
    let Some(domain) = domain else {
        return Ok(());
    };
    if caps.is_empty() || account.tier() == AccountTier::Trusted {
        return Ok(());
    }
    let since = domain.verified_at.unwrap_or(domain.created_at);
    let day = ((OffsetDateTime::now_utc() - since).whole_days().max(0)) as usize;
    let Some(cap) = caps.get(day) else {
        return Ok(());
    };
    let sent = store.domain_sent_today(domain.id).await?;
    if sent >= *cap {
        return Err(CoreError::QuotaExceeded(format!(
            "Warm-up cap: `{}` is on day {} of its warm-up and may send {} emails today ({} sent). \
             The cap rises daily; it is lifted after {} days.",
            domain.name,
            day + 1,
            fmt_n(*cap),
            fmt_n(sent),
            caps.len()
        )));
    }
    Ok(())
}

/// Plan ceilings on resources (domains, webhooks) checked by the API.
pub async fn check_resource_limit(
    store: &PgStore,
    cfg: &CoreConfig,
    account: &Account,
    resource: &str,
) -> Result<()> {
    let limits = store
        .plan_for_account(account)
        .await?
        .effective(&account.limits());
    let (cap, count) = match resource {
        "domain" => (limits.max_domains, store.count_domains(account.id).await?),
        "webhook" => (limits.max_webhooks, store.count_webhooks(account.id).await?),
        _ => return Ok(()),
    };
    match cap {
        Some(cap) if count >= cap as i64 => Err(CoreError::QuotaExceeded(format!(
            "The {} plan allows {} {}{}. Upgrade: {}",
            limits.plan_name,
            cap,
            resource,
            if cap == 1 { "" } else { "s" },
            cfg.upgrade_url
        ))),
        _ => Ok(()),
    }
}

/// Convenience for callers that only have an account id.
pub async fn effective_limits(store: &PgStore, account_id: Uuid) -> Result<EffectiveLimits> {
    let account = store.account_by_id(account_id).await?;
    Ok(store
        .plan_for_account(&account)
        .await?
        .effective(&account.limits()))
}

#[cfg(test)]
mod prepaid_tests {
    use super::display_millicents;

    #[test]
    fn displays_whole_cents_cleanly() {
        assert_eq!(display_millicents(0), "$0.00");
        assert_eq!(display_millicents(100_000), "$1.00"); // $1.00
        assert_eq!(display_millicents(500_000), "$5.00"); // $5.00
    }

    #[test]
    fn displays_fractional_cents_without_losing_precision() {
        // 10 millicents = $0.0001, the price of 1 email at $0.10 / 1,000.
        assert_eq!(display_millicents(10), "$0.0001");
        // 250 millicents = $0.0025 (25 emails at $0.10/1,000).
        assert_eq!(display_millicents(250), "$0.0025");
    }
}
