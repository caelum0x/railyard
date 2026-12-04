// RIT-ANA: per-agent cost/cap chargeback dashboard (plans/railyard.md
// IDEAS 2026-12-04 idea 8, score 1.66, "which ai agent is costing us the
// most"). Unlike pushCapLedger.mjs (a ROLLING 1-hour window, pruned
// aggressively -- correct for rate-limiting, useless for "who has been
// the heaviest user of this repo") this is a plain, never-pruned-by-time
// counter per (owner, repo, agent session): how many pushes that session
// has made, who it belongs to, and when it was first/last seen. "Cost"
// here is deliberately the one real, honest signal this gateway already
// has for free -- push volume -- not an invented dollar figure; a repo
// owner reading this table gets a real, defensible ranking, not a guess.
import { existsSync, mkdirSync, readFileSync, writeFileSync, renameSync, openSync, closeSync, unlinkSync, statSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const DATA_DIR = process.env.RITHUB_AGENT_GATEWAY_DATA_DIR || join(dirname(dirname(fileURLToPath(import.meta.url))), "data");
const STORE_PATH = join(DATA_DIR, "session-cost-ledger.json");
const LOCK_PATH = join(DATA_DIR, "session-cost-ledger.lock");
const LOCK_STALE_MS = 5_000;
const LOCK_WAIT_MS = 2_000;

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
      if (Date.now() > deadline) throw new Error("session-cost-ledger.lock: LOCK_TIMEOUT");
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

function repoKey(owner, repo) {
  return `${owner.toLowerCase()}/${repo.toLowerCase()}`;
}

/** Records one push attempt for `sessionId` against `owner/repo` --
 * called regardless of whether this push is ultimately allowed, held, or
 * blocked (a blocked push still cost real gateway/scan work, and "which
 * session keeps tripping the secret scanner" is itself a useful signal
 * for this same table, not something to hide). Fails open, same stance
 * as pushCapLedger.mjs -- a bug in this bookkeeping must never affect a
 * real push. */
export function recordSessionPush({ owner, repo, sessionId, login }) {
  if (!sessionId) return;
  try {
    withLockSync(() => {
      const store = readStore();
      const key = repoKey(owner, repo);
      const repoEntry = store[key] || {};
      const now = new Date().toISOString();
      const existing = repoEntry[sessionId];
      repoEntry[sessionId] = {
        login: login || existing?.login || null,
        pushCount: (existing?.pushCount || 0) + 1,
        firstSeenAt: existing?.firstSeenAt || now,
        lastSeenAt: now,
      };
      store[key] = repoEntry;
      writeStore(store);
    });
  } catch (err) {
    console.error("session-cost-ledger: failed open (not counted):", err.message);
  }
}

/** Returns this repo's sessions sorted by pushCount descending -- "which
 * agent session is costing this repo the most", the literal question
 * idea 8 is named for. */
export function getCostTable({ owner, repo }) {
  const store = readStore();
  const repoEntry = store[repoKey(owner, repo)] || {};
  return Object.entries(repoEntry)
    .map(([sessionId, v]) => ({ sessionId, ...v }))
    .sort((a, b) => b.pushCount - a.pushCount);
}
