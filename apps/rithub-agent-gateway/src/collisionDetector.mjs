// RIT-ACT: merge-collision detector for parallel agent sessions (plans/
// railyard.md "IDEAS 2026-12-04" idea 7, score 1.73, "two ai agents
// overwrote each other's changes"). `rit push` already avoids the most
// common version of this by auto-routing a session-id-bearing push to
// `agent/<sessionId>` (packages/rithub-cli/src/repo.mjs) -- two agents
// using that path never land on the same branch at all. The real
// remaining gap: a raw `git push` (bypassing `rit push`, or an agent
// that never set RITHUB_AGENT_SESSION_ID) can still push straight to a
// plain shared branch name, and a SECOND agent session doing the same
// thing to the SAME branch, based on a state that's already stale by the
// time it lands, is exactly the silent-overwrite incident this exists to
// catch -- even when git's own fast-forward check has nothing to say
// about it (a force-push already gets held by this gateway's existing
// protected-branch logic; an ordinary push whose `oldrev` is simply
// behind what another session JUST landed is the gap that logic does
// NOT cover, because taken alone it looks like a perfectly normal push).
//
// Ledger: per (owner/repo/branch), remembers the last agent session that
// pushed there and the sha it left behind. ANY different session pushing
// to the SAME branch within the window is flagged -- deliberately not
// narrowed to "only when oldrev looks stale". A live test against
// production (2026-12-04) found exactly why that narrower rule would
// have missed the real incident this exists for: a second session that
// `git fetch`es first and then force-pushes sends an `oldrev` matching
// the first session's real sha (it genuinely saw the latest state) while
// still discarding that session's actual content -- the wire protocol
// has no "this was --force" bit (see bin/start.mjs's own header comment,
// an existing, documented boundary for a DIFFERENT check), so an
// oldrev-match-only rule would have called that case "sequential
// collaboration" when it was really an overwrite. Flagging every
// cross-session same-branch push within the window costs nothing but an
// extra human glance on the genuinely rare case of a correct, intended
// handoff -- the held push still lands the moment anyone approves it.
import { existsSync, mkdirSync, readFileSync, writeFileSync, renameSync, openSync, closeSync, unlinkSync, statSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const DATA_DIR = process.env.RITHUB_AGENT_GATEWAY_DATA_DIR || join(dirname(dirname(fileURLToPath(import.meta.url))), "data");
const STORE_PATH = join(DATA_DIR, "branch-session-ledger.json");
const LOCK_PATH = join(DATA_DIR, "branch-session-ledger.lock");
const LOCK_STALE_MS = 5_000;
const LOCK_WAIT_MS = 2_000;

// Only a push from a DIFFERENT session within this window of the last
// recorded push to the same branch is treated as a live collision risk --
// an old, stale ledger entry (the other session ended hours ago) is not
// worth holding a push over; it just gets overwritten with this push's
// own record below.
export const COLLISION_WINDOW_MS = Number(process.env.RITHUB_COLLISION_WINDOW_MS) > 0 ? Number(process.env.RITHUB_COLLISION_WINDOW_MS) : 15 * 60_000;

function withLockSync(fn) {
  mkdirSync(DATA_DIR, { recursive: true });
  const deadline = Date.now() + LOCK_WAIT_MS;
  for (;;) {
    try {
      const fd = openSync(LOCK_PATH, "wx");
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
      if (Date.now() > deadline) throw new Error("branch-session-ledger.lock: LOCK_TIMEOUT");
      const until = Date.now() + 5 + Math.random() * 15;
      while (Date.now() < until) {}
    }
  }
  try {
    return fn();
  } finally {
    try {
      unlinkSync(LOCK_PATH);
    } catch {}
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

function keyFor(owner, repo, branch) {
  return `${owner.toLowerCase()}/${repo.toLowerCase()}#${branch}`;
}

/**
 * Checks `{ owner, repo, branch, sessionId, oldrev, newrev }` against the
 * ledger and records this push regardless of the outcome (a push that
 * goes on to be held/blocked for some OTHER reason still happened and
 * should still update "who touched this branch last"). Returns
 * `{ collision: false }` or `{ collision: true, reason, otherSessionId,
 * otherSha }`.
 */
export function recordAndCheckCollision({ owner, repo, branch, sessionId, oldrev, newrev }) {
  return withLockSync(() => {
    const store = readStore();
    const key = keyFor(owner, repo, branch);
    const prior = store[key];
    const now = Date.now();

    let result = { collision: false };
    if (prior && prior.sessionId && sessionId && prior.sessionId !== sessionId && now - prior.at < COLLISION_WINDOW_MS) {
      const basedOnLatest = prior.sha === oldrev;
      result = {
        collision: true,
        otherSessionId: prior.sessionId,
        otherSha: prior.sha,
        reason: `agent-gateway: session ${sessionId} is pushing to ${branch} ${basedOnLatest ? "(force-rewriting it, even though it did fetch session " + prior.sessionId + "'s latest sha " + prior.sha.slice(0, 10) + " first)" : "based on " + String(oldrev).slice(0, 10) + ", but session " + prior.sessionId + " already pushed " + prior.sha.slice(0, 10) + " to this same branch"} ${Math.round((now - prior.at) / 1000)}s ago -- two agent sessions touching the same branch this close together is held for a human to check before it lands, whether or not this looked like a clean fast-forward.`,
      };
    }

    store[key] = { sessionId: sessionId || null, sha: newrev, at: now };
    // Opportunistic prune of fully-expired entries so this file never
    // grows unbounded across many branches over a long server lifetime.
    for (const k of Object.keys(store)) {
      if (k !== key && now - store[k].at > COLLISION_WINDOW_MS * 4) delete store[k];
    }
    writeStore(store);
    return result;
  });
}
