-- RIT-POS/TG-ACT 2026-12-02: the item-0 "remaining" gap from the
-- 2026-12-01 agent-volume audit -- "no real human-review queue UI exists
-- for account actions ... if one is ever added, it must go through human
-- review per the owner's rule, not auto-suspend". `key_spread_alert`
-- (migration 0002/sources.rs) is the one real automated account-level
-- action that exists today (auto-pausing a key on a spread spike); it had
-- no review surface beyond a `tracing::warn!` log line. This column pair
-- turns the already-persisted outbox row for that alert into a real
-- reviewable queue: a human operator marks one reviewed through the new
-- `/admin` console section, nothing auto-clears it and nothing auto-acts
-- on it beyond what sources.rs already does (pause-on-spread stays
-- unchanged by this migration).
--
-- `created_at` is new too: the table never had one (only `next_attempt_at`,
-- a retry-scheduling field, not a creation timestamp), so the review queue
-- had no "when did this happen" to sort or display. Existing rows backfill
-- to `now()` once (a few historical Toolgate alert rows at most); only
-- matters for ordering old test rows, not correctness.
ALTER TABLE outbox ADD COLUMN IF NOT EXISTS created_at  TIMESTAMPTZ NOT NULL DEFAULT now();
ALTER TABLE outbox ADD COLUMN IF NOT EXISTS reviewed_at  TIMESTAMPTZ;
ALTER TABLE outbox ADD COLUMN IF NOT EXISTS reviewed_by  TEXT;
CREATE INDEX IF NOT EXISTS outbox_kind_created ON outbox(kind, created_at DESC);
