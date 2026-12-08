//! Plans (`mail_plans`): the limits every send is checked against. Account
//! `limits` JSON may override individual caps (operator-set).

use serde::Serialize;
use time::{Date, Month, OffsetDateTime};

use crate::account::AccountLimits;

/// One row of `mail_plans`. `None` = unlimited.
#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct Plan {
    pub code: String,
    pub name: String,
    pub price_cents: i32,
    pub currency: String,
    pub emails_per_month: Option<i64>,
    pub emails_per_day: Option<i64>,
    pub emails_per_hour: Option<i64>,
    pub max_domains: Option<i32>,
    pub max_webhooks: Option<i32>,
    pub max_message_bytes: Option<i64>,
    pub overage_allowed: bool,
    pub overage_cents_per_1000: i32,
    pub dodo_product_id: Option<String>,
    pub sort_order: i32,
    pub public: bool,
    /// `true` for the pay-as-you-go plan (SCR-1): every send debits a
    /// prepaid balance (`mail_credit_balances`) instead of the post-paid
    /// Dodo usage meter, so no card on file is required.
    pub requires_prepaid_balance: bool,
}

/// The caps that apply to one account after overrides.
#[derive(Debug, Clone, Default, Serialize)]
pub struct EffectiveLimits {
    pub plan: String,
    pub plan_name: String,
    pub emails_per_month: Option<i64>,
    pub emails_per_day: Option<i64>,
    pub emails_per_hour: Option<i64>,
    pub max_domains: Option<i32>,
    pub max_webhooks: Option<i32>,
    pub max_message_bytes: Option<i64>,
    pub overage_allowed: bool,
    pub overage_cents_per_1000: i32,
    pub requires_prepaid_balance: bool,
}

impl Plan {
    /// A plan that caps nothing (used when an account references an unknown
    /// plan code, so a mis-set code never blocks the system account).
    pub fn unlimited(code: &str) -> Self {
        Self {
            code: code.to_string(),
            name: code.to_string(),
            price_cents: 0,
            currency: "USD".into(),
            emails_per_month: None,
            emails_per_day: None,
            emails_per_hour: None,
            max_domains: None,
            max_webhooks: None,
            max_message_bytes: None,
            overage_allowed: false,
            overage_cents_per_1000: 0,
            dodo_product_id: None,
            sort_order: 0,
            public: false,
            requires_prepaid_balance: false,
        }
    }

    /// The exact price of one email in millicents (1/1000 of a cent). Only
    /// meaningful when [`Plan::requires_prepaid_balance`] is set; the two
    /// units match 1:1 because `overage_cents_per_1000` is cents per 1,000
    /// emails, i.e. millicents per 1 email.
    pub fn price_per_email_millicents(&self) -> i64 {
        i64::from(self.overage_cents_per_1000)
    }

    /// Apply the account's own overrides (`mail_accounts.limits`).
    pub fn effective(&self, overrides: &AccountLimits) -> EffectiveLimits {
        EffectiveLimits {
            plan: self.code.clone(),
            plan_name: self.name.clone(),
            emails_per_month: overrides.emails_per_month.or(self.emails_per_month),
            emails_per_day: overrides.emails_per_day.or(self.emails_per_day),
            emails_per_hour: overrides.emails_per_hour.or(self.emails_per_hour),
            max_domains: overrides.max_domains.or(self.max_domains),
            max_webhooks: overrides.max_webhooks.or(self.max_webhooks),
            max_message_bytes: self.max_message_bytes,
            overage_allowed: self.overage_allowed,
            overage_cents_per_1000: self.overage_cents_per_1000,
            requires_prepaid_balance: self.requires_prepaid_balance,
        }
    }

    /// Whether a customer can buy this plan through checkout.
    pub fn is_purchasable(&self) -> bool {
        self.public && self.price_cents > 0 && self.dodo_product_id.is_some()
    }
}

/// Overage cost for `emails` over the included amount, in cents.
pub fn overage_cents(emails: i64, cents_per_1000: i32) -> i64 {
    if emails <= 0 {
        return 0;
    }
    (emails * cents_per_1000 as i64 + 999) / 1000
}

/// `YYYY-MM` of a UTC moment: the billing period key.
pub fn period_key(at: OffsetDateTime) -> String {
    format!("{:04}-{:02}", at.year(), at.month() as u8)
}

/// Start of the current UTC month and the first instant of the next one
/// (when monthly counters reset).
pub fn current_period(now: OffsetDateTime) -> (OffsetDateTime, OffsetDateTime) {
    let start_date = now.date().replace_day(1).unwrap_or(now.date());
    let start = start_date.midnight().assume_utc();
    let (y, m) = match now.month() {
        Month::December => (now.year() + 1, Month::January),
        m => (now.year(), m.next()),
    };
    let next = Date::from_calendar_date(y, m, 1)
        .map(|d| d.midnight().assume_utc())
        .unwrap_or(start);
    (start, next)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepaid_price_per_email_matches_overage_rate_exactly() {
        let mut plan = Plan::unlimited("payg");
        plan.overage_cents_per_1000 = 10; // $0.10 / 1,000 emails
        plan.requires_prepaid_balance = true;
        // $0.10 / 1,000 = $0.0001 / email = 10 millicents / email, no rounding.
        assert_eq!(plan.price_per_email_millicents(), 10);
    }

    #[test]
    fn overage_rounds_up_per_thousand() {
        assert_eq!(overage_cents(0, 80), 0);
        assert_eq!(overage_cents(1, 80), 1);
        assert_eq!(overage_cents(1000, 80), 80);
        assert_eq!(overage_cents(1500, 80), 120);
    }

    #[test]
    fn period_rolls_over_december() {
        let dec = Date::from_calendar_date(2026, Month::December, 15)
            .unwrap()
            .midnight()
            .assume_utc();
        let (start, next) = current_period(dec);
        assert_eq!(start.month(), Month::December);
        assert_eq!((next.year(), next.month()), (2027, Month::January));
        assert_eq!(period_key(dec), "2026-12");
    }
}
