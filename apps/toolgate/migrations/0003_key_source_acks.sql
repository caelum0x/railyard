-- Copied-key detection, grace follow-up: `clear-spread` used to buy zero
-- grace -- if a key was still over its spread threshold later the same UTC
-- day, the very next call re-flagged and re-paused it. Now `clear-spread`
-- snapshots every distinct source already seen for that key today as
-- "acknowledged"; afterwards the key only re-flags once the count of NEW
-- (unacknowledged) sources that day exceeds the same `max(3x 7-day median,
-- +3)` rule. Acknowledgement is per key per UTC day and has no effect once
-- the day rolls over -- there is no blind grace window, only a reset of
-- what's already been looked at.
--
-- `source_hash` is sha256(ip_bucket || '|' || ua_hash) -- a hash of values
-- that are already not a raw IP or User-Agent (see migration 0002), never
-- the raw address or header itself. Same 30-day retention as `key_sources`,
-- enforced the same way (a periodic server-side DELETE, not a DB policy).
CREATE TABLE IF NOT EXISTS key_source_acks (
    key_public_id   TEXT NOT NULL,
    day             DATE NOT NULL,
    source_hash     TEXT NOT NULL,
    acknowledged_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (key_public_id, day, source_hash)
);
CREATE INDEX IF NOT EXISTS key_source_acks_key_day ON key_source_acks(key_public_id, day);
