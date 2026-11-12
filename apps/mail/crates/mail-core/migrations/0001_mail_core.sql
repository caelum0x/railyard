-- Scribase Mail core schema. Independent implementation, written without
-- reference to useSend source. All tables carry the `mail_` prefix; the auth
-- crate owns `auth_*`.

CREATE TABLE IF NOT EXISTS mail_settings (
    key        TEXT PRIMARY KEY,
    value      TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS mail_domains (
    id                   UUID PRIMARY KEY,
    name                 TEXT NOT NULL UNIQUE,
    status               TEXT NOT NULL DEFAULT 'not_started',
    region               TEXT NOT NULL DEFAULT 'eu-frankfurt-1',
    return_path          TEXT NOT NULL DEFAULT 'send',
    dkim_selector        TEXT NOT NULL,
    dkim_private_key_pem TEXT NOT NULL,
    dkim_public_key_b64  TEXT NOT NULL,
    open_tracking        BOOLEAN NOT NULL DEFAULT false,
    click_tracking       BOOLEAN NOT NULL DEFAULT false,
    records              JSONB NOT NULL DEFAULT '[]'::jsonb,
    created_at           TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at           TIMESTAMPTZ NOT NULL DEFAULT now(),
    verified_at          TIMESTAMPTZ
);

CREATE TABLE IF NOT EXISTS mail_api_keys (
    id           UUID PRIMARY KEY,
    name         TEXT NOT NULL,
    key_hash     TEXT NOT NULL UNIQUE,
    key_prefix   TEXT NOT NULL,
    permission   TEXT NOT NULL CHECK (permission IN ('full_access', 'sending_access')),
    domain_id    UUID REFERENCES mail_domains(id) ON DELETE SET NULL,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_used_at TIMESTAMPTZ,
    revoked_at   TIMESTAMPTZ
);

CREATE TABLE IF NOT EXISTS mail_emails (
    id              UUID PRIMARY KEY,
    api_key_id      UUID,
    domain_id       UUID,
    from_address    TEXT NOT NULL,
    to_addresses    TEXT[] NOT NULL,
    cc              TEXT[] NOT NULL DEFAULT '{}',
    bcc             TEXT[] NOT NULL DEFAULT '{}',
    reply_to        TEXT[] NOT NULL DEFAULT '{}',
    subject         TEXT NOT NULL,
    html            TEXT,
    text            TEXT,
    headers         JSONB NOT NULL DEFAULT '{}'::jsonb,
    tags            JSONB NOT NULL DEFAULT '[]'::jsonb,
    attachments     JSONB NOT NULL DEFAULT '[]'::jsonb,
    message_id      TEXT NOT NULL,
    status          TEXT NOT NULL DEFAULT 'queued',
    -- Recipients (to+cc+bcc) still awaiting a final SMTP outcome.
    pending_rcpts   TEXT[] NOT NULL,
    scheduled_at    TIMESTAMPTZ,
    next_attempt_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    attempts        INTEGER NOT NULL DEFAULT 0,
    locked_at       TIMESTAMPTZ,
    last_error      TEXT,
    sent_at         TIMESTAMPTZ,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS mail_emails_queue_idx
    ON mail_emails (next_attempt_at)
    WHERE status IN ('queued', 'scheduled', 'delivery_delayed');
CREATE INDEX IF NOT EXISTS mail_emails_created_idx ON mail_emails (created_at DESC, id DESC);

-- One row per recipient per delivery attempt (the SMTP transcript).
CREATE TABLE IF NOT EXISTS mail_deliveries (
    id          UUID PRIMARY KEY,
    email_id    UUID NOT NULL REFERENCES mail_emails(id) ON DELETE CASCADE,
    rcpt        TEXT NOT NULL,
    code        INTEGER NOT NULL,
    enhanced    TEXT,
    message     TEXT NOT NULL,
    outcome     TEXT NOT NULL,
    remote_host TEXT,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS mail_deliveries_email_idx ON mail_deliveries (email_id);

CREATE TABLE IF NOT EXISTS mail_events (
    id         UUID PRIMARY KEY,
    email_id   UUID NOT NULL REFERENCES mail_emails(id) ON DELETE CASCADE,
    type       TEXT NOT NULL,
    payload    JSONB NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS mail_events_email_idx ON mail_events (email_id, created_at);

CREATE TABLE IF NOT EXISTS mail_suppressions (
    address         TEXT PRIMARY KEY,
    reason          TEXT NOT NULL,
    source_email_id UUID,
    detail          TEXT,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS mail_webhook_endpoints (
    id         UUID PRIMARY KEY,
    url        TEXT NOT NULL,
    events     TEXT[] NOT NULL,
    secret     TEXT NOT NULL,
    status     TEXT NOT NULL DEFAULT 'enabled',
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS mail_webhook_deliveries (
    id              UUID PRIMARY KEY,
    endpoint_id     UUID NOT NULL REFERENCES mail_webhook_endpoints(id) ON DELETE CASCADE,
    event_id        UUID NOT NULL REFERENCES mail_events(id) ON DELETE CASCADE,
    payload         JSONB NOT NULL,
    status          TEXT NOT NULL DEFAULT 'pending',
    attempts        INTEGER NOT NULL DEFAULT 0,
    next_attempt_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    locked_at       TIMESTAMPTZ,
    last_status     INTEGER,
    last_error      TEXT,
    delivered_at    TIMESTAMPTZ,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS mail_webhook_deliveries_queue_idx
    ON mail_webhook_deliveries (next_attempt_at)
    WHERE status = 'pending';

CREATE TABLE IF NOT EXISTS mail_idempotency_keys (
    api_key_id   UUID NOT NULL,
    key          TEXT NOT NULL,
    request_hash TEXT NOT NULL,
    response     JSONB NOT NULL,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (api_key_id, key)
);
