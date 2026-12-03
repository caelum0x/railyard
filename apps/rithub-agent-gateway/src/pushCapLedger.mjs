// RIT-ACT: per-agent-token push-rate cap (LEADER-RITHUB idea #2,
// "No-Volume-Ban Push Gateway" -- 2026-12-03). Closes the real gap found
// while auditing RIT-POS/RIT-ACT's 2026-12-01 "no suspension mechanism
// existed to begin with" pass (plans/railyard.md): that pass proved there
// was never a VOLUME-based suspension to remove, and the new `/limits`
// page (apps/rithub-limits, fa20f735) DISPLAYS the published per-account/
// per-repo caps -- but nothing anywhere actually ENFORCES a cap on an
// individual agent token. A single compromised or runaway agent session
// could still push without limit forever; this module is the missing
// enforcement half, reusing the exact hold-for-human-approval mechanism
// bin/start.mjs already built for force-push/protected-branch/delete
// (never a suspension, never a hard block -- a cap-exceeding push is
// simply queued the same way a force-push is, per the owner's standing
// "no auto-suspend, human review only" rule already applied once to
// Toolgate's copied-key detection).
//
// Scope of this pass: one global, generous, documented cap per
// agent-session-attributed token (default 500 pushes/hour, the exact
// number LEADER-RITHUB's idea #2 names as the example threshold),
// overridable via RITHUB_AGENT_PUSH_CAP_PER_HOUR -- this is still the
// fallback used whenever a token has no cap of its own.
//
// Idea #6 ("Agent Token Scoped Caps Dashboard", shipped 2026-12-03):
// apps/rithub-approvals/src/agentSessionTokens.mjs now stores an optional
// `capPerHour` on a token's own mark record, editable by the signed-in
// human from /user/settings/applications (10..5000/hour, validated
// server-side in apps/rithub-approvals/src/pushCapUsage.mjs). This file
// stays the one place that actually ENFORCES a cap -- it has no new
// per-token storage of its own; bin/start.mjs reads the mark it already
// fetched from apps/rithub-agent-gateway/src/agentLedger.mjs (which is
// itself just a read-only view of that same mark record) and passes
// `mark.capPerHour` in as this function's `capPerHour` argument when set,
// falling back to `DEFAULT_CAP_PER_HOUR` otherwise -- see bin/start.mjs's
// own comment at the call site.
import { existsSync, mkdirSync, readFileSync, writeFileSync, renameSync, openSync, writeFileSync as fsWriteFileSync, closeSync, unlinkSync, statSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { createHash } from "node:crypto";

const DATA_DIR = process.env.RITHUB_AGENT_GATEWAY_DATA_DIR || join(dirname(dirname(fileURLToPath(import.meta.url))), "data");
const STORE_PATH = join(DATA_DIR, "push-cap-ledger.json");
const LOCK_PATH = join(DATA_DIR, "push-cap-ledger.lock");
const LOCK_STALE_MS = 5_000;
const LOCK_WAIT_MS = 2_000;

// Rolling window, not a fixed per-clock-hour bucket -- matches how a human
// would read "500 pushes an hour", and avoids the fixed-window edge case
// where 2x the cap could land in the last+first minute of two adjacent
// clock hours.
export const WINDOW_MS = 3600_000;
export const DEFAULT_CAP_PER_HOUR = Number(process.env.RITHUB_AGENT_PUSH_CAP_PER_HOUR) > 0 ? Number(process.env.RITHUB_AGENT_PUSH_CAP_PER_HOUR) : 500;

export function hashToken(token) {
  return createHash("sha256").update(token, "utf8").digest("hex");
}

function sleep(ms) {
  return new Promise((r) => setTimeout(r, ms));
}

// Tiny synchronous lock file, same pattern as
// apps/rithub-approvals/src/agentSessionTokens.mjs's withLock -- this
// store is written far more often (every single agent push, not just
// token-mint/revoke events), so the lock window is kept short and the
// wait budget small: a request that can't get the lock in 2s falls back
// to "allow" (see recordPushAndCheckCap's catch) rather than ever holding
// up or failing a git push over a lock contention bug in this new code.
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
      if (Date.now() > deadline) throw new Error("push-cap-ledger.lock: LOCK_TIMEOUT");
      const until = Date.now() + 5 + Math.random() * 15;
      while (Date.now() < until) {
        /* short synchronous busy-wait -- this whole critical section is a
         * handful of JSON-sized disk ops, never worth the complexity of a
         * callback-based async lock on the hot push-receive path. */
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

/** Records one push attempt for `token` (by SHA-256 hash only, same
 * never-store-the-raw-token stance as every other file in this feature)
 * and returns whether the push is within the rolling-window cap,
 * COUNTING this attempt. An over-cap attempt is still recorded -- the
 * window reflects "pushes attempted in the last hour", not "pushes that
 * landed", so a run of held-then-approved pushes can't be used to dodge
 * the cap by never actually reducing the recorded count. Fails OPEN (an
 * internal read/write/lock error never blocks or holds a real push --
 * this cap is a governance feature, not a correctness-critical gate, and
 * the architecture's existing stance is "this gateway can only ever ADD a
 * hold, never remove the engine's own normal behavior"; a bug in brand-new
 * code is not grounds to widen that to "can break a push that would
 * otherwise have gone through cleanly"). */
export function recordPushAndCheckCap(token, capPerHour = DEFAULT_CAP_PER_HOUR) {
  // Defensive clamp (idea #6's per-token override is a human-edited value
  // read from a cross-app file this module doesn't own the validation
  // of): anything that isn't a positive finite number falls back to the
  // documented global default rather than ever disabling the cap outright
  // or throwing on a real push.
  const effectiveCapPerHour = Number.isFinite(capPerHour) && capPerHour > 0 ? capPerHour : DEFAULT_CAP_PER_HOUR;
  try {
    return withLockSync(() => {
      const id = hashToken(token);
      const now = Date.now();
      const store = readStore();
      const existing = Array.isArray(store[id]) ? store[id] : [];
      const recent = existing.filter((ts) => typeof ts === "number" && now - ts < WINDOW_MS);
      const withinCapBeforeThis = recent.length < effectiveCapPerHour;
      recent.push(now);
      store[id] = recent;
      // Opportunistic prune of other tokens' fully-expired entries so this
      // file never grows unbounded across many distinct agent tokens.
      for (const key of Object.keys(store)) {
        if (key === id) continue;
        const kept = (store[key] || []).filter((ts) => typeof ts === "number" && now - ts < WINDOW_MS);
        if (kept.length) store[key] = kept;
        else delete store[key];
      }
      writeStore(store);
      return { allowed: withinCapBeforeThis, countThisWindow: recent.length, capPerHour: effectiveCapPerHour };
    });
  } catch (err) {
    console.error("push-cap-ledger: failed open (allowing the push):", err.message);
    return { allowed: true, countThisWindow: null, capPerHour: effectiveCapPerHour, error: err.message };
  }
}
