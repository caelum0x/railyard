-- Multi-tenant accounts. Independent implementation, written without
-- reference to useSend source.
--
-- Every existing table gains `account_id NOT NULL`. Rows that already exist
-- (single-tenant installs) are backfilled into the default/system account
-- 00000000-0000-0000-0000-000000000001, which also serves internal senders
-- (mail-auth's `CoreSender`) and the `create-key` CLI.

CREATE TABLE IF NOT EXISTS mail_accounts (
    id         UUID PRIMARY KEY,
    name       TEXT NOT NULL,
    plan       TEXT NOT NULL DEFAULT 'free',
    status     TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'paused', 'suspended')),
    limits     JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

INSERT INTO mail_accounts (id, name, plan, status, limits)
VALUES ('00000000-0000-0000-0000-000000000001', 'Default account', 'system', 'active', '{}'::jsonb)
ON CONFLICT (id) DO NOTHING;

-- user_id is the `sub` of a mail-auth session JWT (auth_users.id as text).
CREATE TABLE IF NOT EXISTS mail_account_members (
    account_id UUID NOT NULL REFERENCES mail_accounts(id) ON DELETE CASCADE,
    user_id    TEXT NOT NULL,
    email      TEXT NOT NULL,
    role       TEXT NOT NULL CHECK (role IN ('owner', 'admin', 'developer', 'viewer')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (account_id, user_id)
);
CREATE INDEX IF NOT EXISTS mail_account_members_user_idx ON mail_account_members (user_id);
CREATE INDEX IF NOT EXISTS mail_account_members_email_idx ON mail_account_members (lower(email));

-- Pending invitations. token_hash is SHA-256 of the link secret.
CREATE TABLE IF NOT EXISTS mail_account_invites (
    id          UUID PRIMARY KEY,
    account_id  UUID NOT NULL REFERENCES mail_accounts(id) ON DELETE CASCADE,
    email       TEXT NOT NULL,
    role        TEXT NOT NULL CHECK (role IN ('admin', 'developer', 'viewer')),
    token_hash  TEXT NOT NULL UNIQUE,
    invited_by  TEXT NOT NULL,
    expires_at  TIMESTAMPTZ NOT NULL,
    accepted_at TIMESTAMPTZ,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX IF NOT EXISTS mail_account_invites_pending_idx
    ON mail_account_invites (account_id, lower(email)) WHERE accepted_at IS NULL;

-- ---------------------------------------------------------------- domains
ALTER TABLE mail_domains ADD COLUMN IF NOT EXISTS account_id UUID;
UPDATE mail_domains SET account_id = '00000000-0000-0000-0000-000000000001' WHERE account_id IS NULL;
ALTER TABLE mail_domains ALTER COLUMN account_id SET NOT NULL;
ALTER TABLE mail_domains DROP CONSTRAINT IF EXISTS mail_domains_account_fk;
ALTER TABLE mail_domains ADD CONSTRAINT mail_domains_account_fk
    FOREIGN KEY (account_id) REFERENCES mail_accounts(id) ON DELETE CASCADE;
-- A name may be registered by several accounts while pending, but only one
-- of them can hold it verified.
ALTER TABLE mail_domains DROP CONSTRAINT IF EXISTS mail_domains_name_key;
CREATE UNIQUE INDEX IF NOT EXISTS mail_domains_account_name_idx ON mail_domains (account_id, name);
CREATE UNIQUE INDEX IF NOT EXISTS mail_domains_verified_name_idx
    ON mail_domains (name) WHERE status = 'verified';

-- --------------------------------------------------------------- api keys
ALTER TABLE mail_api_keys ADD COLUMN IF NOT EXISTS account_id UUID;
ALTER TABLE mail_api_keys ADD COLUMN IF NOT EXISTS is_test BOOLEAN NOT NULL DEFAULT false;
UPDATE mail_api_keys SET account_id = '00000000-0000-0000-0000-000000000001' WHERE account_id IS NULL;
ALTER TABLE mail_api_keys ALTER COLUMN account_id SET NOT NULL;
ALTER TABLE mail_api_keys DROP CONSTRAINT IF EXISTS mail_api_keys_account_fk;
ALTER TABLE mail_api_keys ADD CONSTRAINT mail_api_keys_account_fk
    FOREIGN KEY (account_id) REFERENCES mail_accounts(id) ON DELETE CASCADE;
CREATE INDEX IF NOT EXISTS mail_api_keys_account_idx ON mail_api_keys (account_id, created_at DESC);

-- ----------------------------------------------------------------- emails
ALTER TABLE mail_emails ADD COLUMN IF NOT EXISTS account_id UUID;
ALTER TABLE mail_emails ADD COLUMN IF NOT EXISTS test BOOLEAN NOT NULL DEFAULT false;
UPDATE mail_emails SET account_id = '00000000-0000-0000-0000-000000000001' WHERE account_id IS NULL;
ALTER TABLE mail_emails ALTER COLUMN account_id SET NOT NULL;
ALTER TABLE mail_emails DROP CONSTRAINT IF EXISTS mail_emails_account_fk;
ALTER TABLE mail_emails ADD CONSTRAINT mail_emails_account_fk
    FOREIGN KEY (account_id) REFERENCES mail_accounts(id) ON DELETE CASCADE;
CREATE INDEX IF NOT EXISTS mail_emails_account_created_idx
    ON mail_emails (account_id, created_at DESC, id DESC);

-- ------------------------------------------------------------- deliveries
ALTER TABLE mail_deliveries ADD COLUMN IF NOT EXISTS account_id UUID;
UPDATE mail_deliveries d SET account_id = e.account_id
    FROM mail_emails e WHERE d.email_id = e.id AND d.account_id IS NULL;
ALTER TABLE mail_deliveries ALTER COLUMN account_id SET NOT NULL;
CREATE INDEX IF NOT EXISTS mail_deliveries_account_idx ON mail_deliveries (account_id, created_at DESC);

-- ----------------------------------------------------------------- events
ALTER TABLE mail_events ADD COLUMN IF NOT EXISTS account_id UUID;
UPDATE mail_events ev SET account_id = e.account_id
    FROM mail_emails e WHERE ev.email_id = e.id AND ev.account_id IS NULL;
ALTER TABLE mail_events ALTER COLUMN account_id SET NOT NULL;
CREATE INDEX IF NOT EXISTS mail_events_account_idx ON mail_events (account_id, created_at DESC);

-- ----------------------------------------------------------- suppressions
-- Per-account list; the global list below applies to every account.
ALTER TABLE mail_suppressions ADD COLUMN IF NOT EXISTS account_id UUID;
UPDATE mail_suppressions SET account_id = '00000000-0000-0000-0000-000000000001' WHERE account_id IS NULL;
ALTER TABLE mail_suppressions ALTER COLUMN account_id SET NOT NULL;
ALTER TABLE mail_suppressions DROP CONSTRAINT IF EXISTS mail_suppressions_pkey;
ALTER TABLE mail_suppressions ADD PRIMARY KEY (account_id, address);
ALTER TABLE mail_suppressions DROP CONSTRAINT IF EXISTS mail_suppressions_account_fk;
ALTER TABLE mail_suppressions ADD CONSTRAINT mail_suppressions_account_fk
    FOREIGN KEY (account_id) REFERENCES mail_accounts(id) ON DELETE CASCADE;

CREATE TABLE IF NOT EXISTS mail_global_suppressions (
    address         TEXT PRIMARY KEY,
    reason          TEXT NOT NULL,
    source_email_id UUID,
    detail          TEXT,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now()
);
INSERT INTO mail_global_suppressions (address, reason, source_email_id, detail, created_at)
    SELECT address, reason, source_email_id, detail, created_at FROM mail_suppressions
    WHERE reason IN ('hard_bounce', 'complaint')
ON CONFLICT (address) DO NOTHING;

-- --------------------------------------------------------------- webhooks
ALTER TABLE mail_webhook_endpoints ADD COLUMN IF NOT EXISTS account_id UUID;
UPDATE mail_webhook_endpoints SET account_id = '00000000-0000-0000-0000-000000000001' WHERE account_id IS NULL;
ALTER TABLE mail_webhook_endpoints ALTER COLUMN account_id SET NOT NULL;
ALTER TABLE mail_webhook_endpoints DROP CONSTRAINT IF EXISTS mail_webhook_endpoints_account_fk;
ALTER TABLE mail_webhook_endpoints ADD CONSTRAINT mail_webhook_endpoints_account_fk
    FOREIGN KEY (account_id) REFERENCES mail_accounts(id) ON DELETE CASCADE;
CREATE INDEX IF NOT EXISTS mail_webhook_endpoints_account_idx ON mail_webhook_endpoints (account_id);

ALTER TABLE mail_webhook_deliveries ADD COLUMN IF NOT EXISTS account_id UUID;
UPDATE mail_webhook_deliveries d SET account_id = w.account_id
    FROM mail_webhook_endpoints w WHERE d.endpoint_id = w.id AND d.account_id IS NULL;
ALTER TABLE mail_webhook_deliveries ALTER COLUMN account_id SET NOT NULL;
CREATE INDEX IF NOT EXISTS mail_webhook_deliveries_account_idx ON mail_webhook_deliveries (account_id, created_at DESC);

-- ------------------------------------------------------------ idempotency
ALTER TABLE mail_idempotency_keys ADD COLUMN IF NOT EXISTS account_id UUID;
UPDATE mail_idempotency_keys i SET account_id = k.account_id
    FROM mail_api_keys k WHERE i.api_key_id = k.id AND i.account_id IS NULL;
UPDATE mail_idempotency_keys SET account_id = '00000000-0000-0000-0000-000000000001' WHERE account_id IS NULL;
ALTER TABLE mail_idempotency_keys ALTER COLUMN account_id SET NOT NULL;

-- -------------------------------------------------------------- audit log
CREATE TABLE IF NOT EXISTS mail_audit_log (
    id          UUID PRIMARY KEY,
    account_id  UUID NOT NULL REFERENCES mail_accounts(id) ON DELETE CASCADE,
    actor_type  TEXT NOT NULL,      -- api_key | user | system
    actor_id    TEXT NOT NULL,
    actor_label TEXT,
    action      TEXT NOT NULL,      -- e.g. api_key.created
    target_type TEXT NOT NULL,
    target_id   TEXT,
    detail      JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS mail_audit_log_account_idx ON mail_audit_log (account_id, created_at DESC, id DESC);

-- ------------------------------------------------------------------ usage
-- Daily counters per account. Real sends bump emails_sent + recipients;
-- test-mode sends only bump emails_test and never count toward limits.
CREATE TABLE IF NOT EXISTS mail_usage (
    account_id  UUID NOT NULL REFERENCES mail_accounts(id) ON DELETE CASCADE,
    day         DATE NOT NULL,
    emails_sent BIGINT NOT NULL DEFAULT 0,
    emails_test BIGINT NOT NULL DEFAULT 0,
    recipients  BIGINT NOT NULL DEFAULT 0,
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (account_id, day)
);
INSERT INTO mail_usage (account_id, day, emails_sent, emails_test, recipients)
    SELECT account_id, (created_at AT TIME ZONE 'UTC')::date, count(*), 0,
           sum(cardinality(to_addresses) + cardinality(cc) + cardinality(bcc))
    FROM mail_emails WHERE status <> 'canceled'
    GROUP BY account_id, (created_at AT TIME ZONE 'UTC')::date
ON CONFLICT (account_id, day) DO NOTHING;
