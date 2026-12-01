-- Copied-key detection: has one Relay key suddenly started coming from far
-- more places than it normally does (a sign it was copied into other
-- agents, not just a busy real customer)?

ALTER TABLE api_keys ADD COLUMN IF NOT EXISTS auto_pause_on_spread BOOLEAN NOT NULL DEFAULT false;
ALTER TABLE api_keys ADD COLUMN IF NOT EXISTS spread_paused_at TIMESTAMPTZ;

-- One row per key, per UTC day, per distinct (truncated IP, UA-family hash)
-- source -- never a raw IP, never a raw User-Agent. 30-day retention is
-- enforced by the server (a periodic DELETE WHERE day < now() - 30d), not a
-- DB-level policy, so it survives a store swap.
CREATE TABLE IF NOT EXISTS key_sources (
    key_public_id   TEXT NOT NULL,
    day             DATE NOT NULL,
    ip_bucket       TEXT NOT NULL,
    ua_hash         TEXT NOT NULL,
    first_seen_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (key_public_id, day, ip_bucket, ua_hash)
);
CREATE INDEX IF NOT EXISTS key_sources_key_day ON key_sources(key_public_id, day);

-- The one day each key was last flagged, so the daily alert fires once.
CREATE TABLE IF NOT EXISTS key_spread_flags (
    key_public_id     TEXT PRIMARY KEY,
    last_flagged_day  DATE NOT NULL,
    updated_at        TIMESTAMPTZ NOT NULL DEFAULT now()
);
