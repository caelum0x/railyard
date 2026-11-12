-- Scribase Mail deliverability monitoring. All tables carry the `dlv_` prefix.
-- Other crates' tables (`mail_*`, `inb_*`, `mta_*`) are only ever read.

CREATE TABLE IF NOT EXISTS dlv_check_runs (
    id          UUID PRIMARY KEY,
    job         TEXT NOT NULL,
    started_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    finished_at TIMESTAMPTZ,
    ok          BOOLEAN,
    error       TEXT,
    summary     JSONB NOT NULL DEFAULT '{}'::jsonb
);
CREATE INDEX IF NOT EXISTS dlv_check_runs_job_idx ON dlv_check_runs (job, started_at DESC);

CREATE TABLE IF NOT EXISTS dlv_blocklist_results (
    id          UUID PRIMARY KEY,
    checked_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    target      TEXT NOT NULL,
    target_kind TEXT NOT NULL CHECK (target_kind IN ('ip', 'domain')),
    list_name   TEXT NOT NULL,
    zone        TEXT NOT NULL,
    verdict     TEXT NOT NULL CHECK (verdict IN ('listed', 'clean', 'refused', 'unknown')),
    codes       TEXT[] NOT NULL DEFAULT '{}',
    detail      TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS dlv_blocklist_results_latest_idx
    ON dlv_blocklist_results (target, list_name, checked_at DESC);

CREATE TABLE IF NOT EXISTS dlv_auth_results (
    id          UUID PRIMARY KEY,
    checked_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    subject     TEXT NOT NULL,          -- domain, or sending IP for PTR
    check_name  TEXT NOT NULL,          -- spf, dkim, dmarc, mta_sts, tls_rpt, bimi, ptr
    status      TEXT NOT NULL CHECK (status IN ('ok', 'warn', 'fail', 'skip')),
    detail      TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS dlv_auth_results_latest_idx
    ON dlv_auth_results (subject, check_name, checked_at DESC);

CREATE TABLE IF NOT EXISTS dlv_stats_snapshots (
    id          UUID PRIMARY KEY,
    taken_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    window_name TEXT NOT NULL,          -- 1h, 24h, 7d
    scope_kind  TEXT NOT NULL,          -- all, provider, domain, api_key
    scope       TEXT NOT NULL,
    total       BIGINT NOT NULL,
    delivered   BIGINT NOT NULL,
    deferred    BIGINT NOT NULL,
    bounced     BIGINT NOT NULL,
    complained  BIGINT NOT NULL,
    failed      BIGINT NOT NULL
);
CREATE INDEX IF NOT EXISTS dlv_stats_snapshots_idx
    ON dlv_stats_snapshots (scope_kind, scope, window_name, taken_at DESC);

CREATE TABLE IF NOT EXISTS dlv_dmarc_sources (
    id          UUID PRIMARY KEY,
    checked_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    source_ip   TEXT NOT NULL,
    total       BIGINT NOT NULL,
    passed      BIGINT NOT NULL,
    pass_rate   DOUBLE PRECISION
);

CREATE TABLE IF NOT EXISTS dlv_postmaster_results (
    id          UUID PRIMARY KEY,
    fetched_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    domain      TEXT NOT NULL,
    metric      TEXT NOT NULL,
    stat_date   DATE,
    value       DOUBLE PRECISION,
    raw         JSONB NOT NULL DEFAULT '{}'::jsonb
);
CREATE INDEX IF NOT EXISTS dlv_postmaster_results_idx
    ON dlv_postmaster_results (domain, metric, fetched_at DESC);

-- One row per rule key; alerts notify only on inactive->active and active->inactive.
CREATE TABLE IF NOT EXISTS dlv_alert_state (
    rule_key         TEXT PRIMARY KEY,
    active           BOOLEAN NOT NULL,
    severity         TEXT NOT NULL,
    message          TEXT NOT NULL,
    since            TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_evaluated   TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_notified_at TIMESTAMPTZ
);

CREATE TABLE IF NOT EXISTS dlv_alert_history (
    id           UUID PRIMARY KEY,
    rule_key     TEXT NOT NULL,
    transition   TEXT NOT NULL CHECK (transition IN ('fired', 'resolved')),
    severity     TEXT NOT NULL,
    message      TEXT NOT NULL,
    details      JSONB NOT NULL DEFAULT '{}'::jsonb,
    notified_via TEXT[] NOT NULL DEFAULT '{}',
    notify_error TEXT,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS dlv_alert_history_idx ON dlv_alert_history (created_at DESC);
