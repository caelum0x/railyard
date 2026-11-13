-- Plans + billing state (Dodo Payments) and abuse controls (sandbox tier,
-- auto-pause, signup throttles, operator alerts).
-- Independent implementation, written without reference to useSend source.

-- ------------------------------------------------------------------ plans
-- Limits live here, not in handlers. NULL = unlimited. `system` is the
-- built-in account's plan (no caps); `public = false` hides it from pricing.
CREATE TABLE IF NOT EXISTS mail_plans (
    code                    TEXT PRIMARY KEY,
    name                    TEXT NOT NULL,
    price_cents             INTEGER NOT NULL DEFAULT 0,
    currency                TEXT NOT NULL DEFAULT 'USD',
    emails_per_month        BIGINT,
    emails_per_day          BIGINT,
    emails_per_hour         BIGINT,
    max_domains             INTEGER,
    max_webhooks            INTEGER,
    max_message_bytes       BIGINT,
    overage_allowed         BOOLEAN NOT NULL DEFAULT false,
    overage_cents_per_1000  INTEGER NOT NULL DEFAULT 0,
    dodo_product_id         TEXT,
    sort_order              INTEGER NOT NULL DEFAULT 0,
    public                  BOOLEAN NOT NULL DEFAULT true,
    updated_at              TIMESTAMPTZ NOT NULL DEFAULT now()
);

INSERT INTO mail_plans (code, name, price_cents, emails_per_month, emails_per_day, emails_per_hour,
                        max_domains, max_webhooks, max_message_bytes, overage_allowed,
                        overage_cents_per_1000, sort_order, public)
VALUES
    ('free',   'Free',   0,    3000,   100,  50,    1,    1,  10485760, false,  0, 0, true),
    ('pro',    'Pro',    2000, 50000,  NULL, 2000,  10,   5,  41943040, true,  80, 1, true),
    ('scale',  'Scale',  9000, 150000, NULL, 10000, 1000, 20, 41943040, true,  60, 2, true),
    ('system', 'System', 0,    NULL,   NULL, NULL,  NULL, NULL, NULL,   false,  0, 99, false)
ON CONFLICT (code) DO NOTHING;

-- --------------------------------------------------------------- accounts
-- tier: sandbox (new signups: only team addresses until a domain is verified
-- and the first sends look healthy) → standard → trusted (operator-set).
ALTER TABLE mail_accounts ADD COLUMN IF NOT EXISTS tier TEXT NOT NULL DEFAULT 'sandbox';
ALTER TABLE mail_accounts ADD COLUMN IF NOT EXISTS tier_changed_at TIMESTAMPTZ NOT NULL DEFAULT now();
ALTER TABLE mail_accounts ADD COLUMN IF NOT EXISTS paused_reason TEXT;
ALTER TABLE mail_accounts ADD COLUMN IF NOT EXISTS paused_at TIMESTAMPTZ;
-- Accounts that exist before this migration predate the sandbox gate; the
-- built-in system account (auth emails, invitations) is always trusted.
UPDATE mail_accounts SET tier = 'standard' WHERE tier = 'sandbox' AND created_at < now();
UPDATE mail_accounts SET tier = 'trusted' WHERE id = '00000000-0000-0000-0000-000000000001';
ALTER TABLE mail_accounts DROP CONSTRAINT IF EXISTS mail_accounts_tier_chk;
ALTER TABLE mail_accounts ADD CONSTRAINT mail_accounts_tier_chk
    CHECK (tier IN ('sandbox', 'standard', 'trusted'));

-- Account-level events (account.paused / account.resumed) have no email.
ALTER TABLE mail_events ALTER COLUMN email_id DROP NOT NULL;

-- ---------------------------------------------------------------- billing
CREATE TABLE IF NOT EXISTS mail_billing_customers (
    account_id            UUID PRIMARY KEY REFERENCES mail_accounts(id) ON DELETE CASCADE,
    dodo_customer_id      TEXT,
    dodo_subscription_id  TEXT,
    status                TEXT NOT NULL DEFAULT 'none',   -- none | active | on_hold | past_due | cancelling | cancelled | failed | expired
    plan                  TEXT,
    current_period_end    TIMESTAMPTZ,
    downgrade_at          TIMESTAMPTZ,
    last_event_type       TEXT,
    last_event_at         TIMESTAMPTZ,
    created_at            TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at            TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS mail_billing_customers_cust_idx ON mail_billing_customers (dodo_customer_id);
CREATE INDEX IF NOT EXISTS mail_billing_customers_sub_idx ON mail_billing_customers (dodo_subscription_id);

-- Every processed Dodo webhook (idempotency on `webhook-id`).
CREATE TABLE IF NOT EXISTS mail_billing_events (
    webhook_id  TEXT PRIMARY KEY,
    type        TEXT NOT NULL,
    account_id  UUID,
    payload     JSONB NOT NULL,
    received_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- Outbox of overage usage events for the Dodo meter: one row per increment,
-- event_id = overage:<account>:<period>:<seq>, so retries never double-bill.
CREATE TABLE IF NOT EXISTS mail_usage_reports (
    event_id    TEXT PRIMARY KEY,
    account_id  UUID NOT NULL REFERENCES mail_accounts(id) ON DELETE CASCADE,
    period      TEXT NOT NULL,              -- YYYY-MM (UTC)
    seq         INTEGER NOT NULL,
    quantity    BIGINT NOT NULL,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    reported_at TIMESTAMPTZ,
    last_error  TEXT
);
CREATE INDEX IF NOT EXISTS mail_usage_reports_pending_idx ON mail_usage_reports (created_at) WHERE reported_at IS NULL;
CREATE INDEX IF NOT EXISTS mail_usage_reports_account_period_idx ON mail_usage_reports (account_id, period);

-- ------------------------------------------------------------------ abuse
-- Fixed-window counters (signup per IP / per email domain, ...).
CREATE TABLE IF NOT EXISTS mail_throttles (
    bucket       TEXT NOT NULL,
    window_start TIMESTAMPTZ NOT NULL,
    count        INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (bucket, window_start)
);

-- Operator alerts (auto-pause, signup anomalies); delivered by the alert
-- worker to ALERT_WEBHOOK_URL / ALERT_EMAIL_TO.
CREATE TABLE IF NOT EXISTS mail_abuse_alerts (
    id              UUID PRIMARY KEY,
    account_id      UUID REFERENCES mail_accounts(id) ON DELETE CASCADE,
    kind            TEXT NOT NULL,
    severity        TEXT NOT NULL DEFAULT 'warning',
    detail          JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    delivered_at    TIMESTAMPTZ,
    acknowledged_at TIMESTAMPTZ
);
CREATE INDEX IF NOT EXISTS mail_abuse_alerts_pending_idx ON mail_abuse_alerts (created_at) WHERE delivered_at IS NULL;
