// RIT-MON (2026-12-05): the literal Free-tier limit rithub.dev/pricing
// publishes ("Built for agent-volume commits... Free plan: up to 500
// pushes/day per repo and 2,000 commits/day per account... Pro, Team, and
// Enterprise: no push or commit limit at all") had a real, QA-verified
// counter behind it (apps/rithub-limits/src/pushUsage.mjs, reading the
// engine's own Postgres) but that counter was DISPLAY ONLY -- its own file
// header says so explicitly ("Nothing here ever writes to the database or
// blocks a push"). Nothing anywhere actually held a push for exceeding it.
// `pushCapLedger.mjs` next to this file is a different, pre-existing
// governance cap (idea #2, "No-Volume-Ban Push Gateway") -- per AGENT
// TOKEN, per ROLLING HOUR, default 500/hour: a much more generous, token-
// scoped anti-runaway-agent safety net, not the per-repo-per-day number
// the pricing page actually promises. This file is the literal one: per
// (account login, repo), rolling 24h, cap 500 -- the exact number and
// scope already published, never invented here.
//
// Same tiny synchronous-lock, rolling-window, fail-open JSON-file shape as
// pushCapLedger.mjs in this same directory (copied on purpose -- these two
// ledgers track genuinely different things and have no reason to share
// storage or a lock).
import { existsSync, mkdirSync, readFileSync, writeFileSync, renameSync, openSync, writeFileSync as fsWriteFileSync, closeSync, unlinkSync, statSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { createHash } from "node:crypto";

const DATA_DIR = process.env.RITHUB_AGENT_GATEWAY_DATA_DIR || join(dirname(dirname(fileURLToPath(import.meta.url))), "data");
const STORE_PATH = join(DATA_DIR, "daily-push-cap-ledger.json");
const LOCK_PATH = join(DATA_DIR, "daily-push-cap-ledger.lock");
const LOCK_STALE_MS = 5_000;
const LOCK_WAIT_MS = 2_000;

// 24h rolling, not a fixed UTC-midnight bucket -- matches "500 pushes a
// day" the way a human reads it, and avoids 2x the cap landing either side
// of a clock-day boundary.
export const WINDOW_MS = 86_400_000;
// The exact number rithub.dev/pricing already publishes for Free -- never
// a new number invented for this ledger.
export const DEFAULT_DAILY_PUSH_CAP = Number(process.env.RITHUB_DAILY_PUSH_CAP) > 0 ? Number(process.env.RITHUB_DAILY_PUSH_CAP) : 500;

function keyFor(login, owner, repo) {
  // Hashed the same way every other file in this feature treats an
  // identity it stores (agentLedger.mjs/pushCapLedger.mjs never store a
  // raw token; this key isn't secret, but keeping one consistent
  // "never store a readable login+repo pair verbatim on disk" habit costs
  // nothing and avoids this file being the one place that doesn't).
  return createHash("sha256").update(`${login}\u0000${owner}/${repo}`, "utf8").digest("hex");
}

function sleep(ms) {
  return new Promise((r) => setTimeout(r, ms));
}

function withLockSync(fn) {
  mkdirSync(DATA_DIR, { recursive: true });
  const deadline = Date.now() + LOCK_WAIT_MS;
  for (;;) {
    try {
      const fd = openSync(LOCK_PATH, "wx");
      fsWriteFileSync(fd, String(process.pid));
      closeSync(fd);
      break;
    } catch (err) {
      if (err.code !== "EEXIST") throw err;
      try {
        if (Date.now() - statSync(LOCK_PATH).mtimeMs > LOCK_STALE_MS) {
          unlinkSync(LOCK_PATH);
          continue;
        }
      } catch {
        continue;
      }
      if (Date.now() > deadline) throw new Error("daily-push-cap-ledger.lock: LOCK_TIMEOUT");
      const until = Date.now() + 5 + Math.random() * 15;
      while (Date.now() < until) {
        /* short synchronous busy-wait, same stance as pushCapLedger.mjs --
         * this critical section is a handful of small disk ops. */
      }
    }
  }
  try {
    return fn();
  } finally {
    try {
      unlinkSync(LOCK_PATH);
    } catch {
      /* already gone -- fine */
    }
  }
}

function readStore() {
  if (!existsSync(STORE_PATH)) return {};
  try {
    const raw = JSON.parse(readFileSync(STORE_PATH, "utf8"));
    return raw && typeof raw === "object" ? raw : {};
  } catch {
    return {};
  }
}

function writeStore(store) {
  mkdirSync(DATA_DIR, { recursive: true });
  const tmp = `${STORE_PATH}.tmp.${process.pid}.${Date.now()}`;
  writeFileSync(tmp, JSON.stringify(store));
  renameSync(tmp, STORE_PATH);
}

/** Records one push attempt for (`login`, `owner/repo`) and returns
 * whether it is within the rolling-24h per-repo cap, COUNTING this
 * attempt (same "counts attempts, not landings" stance as
 * pushCapLedger.mjs, so a held-then-approved push can't be replayed to
 * dodge the cap). Only ever called for a login this pass has already
 * confirmed is NOT Pro/Team (see bin/start.mjs) -- this ledger has no
 * entitlement awareness of its own, on purpose, same separation of
 * concerns entitlementStatus.mjs already keeps from pushCapLedger.mjs.
 * Fails OPEN: an internal read/write/lock error never blocks a real push
 * over a bug in this governance feature (same stance as every other
 * ledger in this directory). This ledger starts empty the day it was
 * deployed -- a login's push history from before this pass shipped is
 * never counted against it, so nobody already active loses access on
 * day one (grandfathered by construction, not a special case). */
export function recordDailyPushAndCheckCap(login, owner, repo, capPerDay = DEFAULT_DAILY_PUSH_CAP) {
  const effectiveCap = Number.isFinite(capPerDay) && capPerDay > 0 ? capPerDay : DEFAULT_DAILY_PUSH_CAP;
  try {
    return withLockSync(() => {
      const id = keyFor(login, owner, repo);
      const now = Date.now();
      const store = readStore();
      const existing = Array.isArray(store[id]) ? store[id] : [];
      const recent = existing.filter((ts) => typeof ts === "number" && now - ts < WINDOW_MS);
      const withinCapBeforeThis = recent.length < effectiveCap;
      recent.push(now);
      store[id] = recent;
      for (const key of Object.keys(store)) {
        if (key === id) continue;
        const kept = (store[key] || []).filter((ts) => typeof ts === "number" && now - ts < WINDOW_MS);
        if (kept.length) store[key] = kept;
        else delete store[key];
      }
      writeStore(store);
      return { allowed: withinCapBeforeThis, countThisWindow: recent.length, capPerDay: effectiveCap };
    });
  } catch (err) {
    console.error("daily-push-cap-ledger: failed open (allowing the push):", err.message);
    return { allowed: true, countThisWindow: null, capPerDay: effectiveCap, error: err.message };
  }
}
