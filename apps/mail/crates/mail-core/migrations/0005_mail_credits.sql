-- SCR-1: the $0-base pay-per-send Mail plan ("payg" — Pay as you go). No
-- monthly fee, no included volume; every email debits a prepaid balance
-- instead of being billed through Dodo's post-paid usage meter (which needs
-- a card on file via `mail_billing_customers.dodo_customer_id` — see
-- `metered_accounts()`). Balances are tracked in millicents (1 millicent =
-- 1/1000 of a cent = $0.00001) so `overage_cents_per_1000` (cents per 1,000
-- emails) converts to an exact per-email price with no rounding:
-- price_per_email_millicents = overage_cents_per_1000.

ALTER TABLE mail_plans ADD COLUMN IF NOT EXISTS requires_prepaid_balance BOOLEAN NOT NULL DEFAULT false;

-- Keep free=0 / pro=1 / scale=2 but make room so "payg" sorts between free
-- and pro (ties break alphabetically, and 'payg' < 'pro', but doing this
-- explicitly keeps the ladder legible instead of relying on that quirk).
UPDATE mail_plans SET sort_order = 2 WHERE code = 'pro' AND sort_order = 1;
UPDATE mail_plans SET sort_order = 3 WHERE code = 'scale' AND sort_order = 2;

INSERT INTO mail_plans (code, name, price_cents, emails_per_month, emails_per_day, emails_per_hour,
                        max_domains, max_webhooks, max_message_bytes, overage_allowed,
                        overage_cents_per_1000, sort_order, public, requires_prepaid_balance)
VALUES
    ('payg', 'Pay as you go', 0, 0, NULL, 2000, 10, 5, 41943040, true, 10, 1, true, true)
ON CONFLICT (code) DO UPDATE SET requires_prepaid_balance = true;

-- ------------------------------------------------------------- credits
-- One row per account; the balance every send on a prepaid plan debits.
CREATE TABLE IF NOT EXISTS mail_credit_balances (
    account_id          UUID PRIMARY KEY REFERENCES mail_accounts(id) ON DELETE CASCADE,
    balance_millicents   BIGINT NOT NULL DEFAULT 0,
    updated_at           TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- One row per top-up attempt; `request_id` is the idempotency key shared by
-- the checkout's metadata, the webhook and the return-URL confirm call, so
-- a replay of any of the three never double-credits.
CREATE TABLE IF NOT EXISTS mail_credit_topups (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    account_id          UUID NOT NULL REFERENCES mail_accounts(id) ON DELETE CASCADE,
    request_id          TEXT NOT NULL,
    amount_cents        INTEGER NOT NULL,
    credit_millicents   BIGINT NOT NULL,
    status              TEXT NOT NULL DEFAULT 'pending', -- pending | paid
    checkout_session_id TEXT,
    dodo_payment_id     TEXT,
    created_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    paid_at             TIMESTAMPTZ,
    UNIQUE (account_id, request_id)
);
CREATE INDEX IF NOT EXISTS mail_credit_topups_session_idx ON mail_credit_topups (checkout_session_id);
