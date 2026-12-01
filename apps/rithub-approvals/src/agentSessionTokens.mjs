// RIT-ACT gap 1 (2026-12-01): server-side enforcement needs a durable,
// server-visible signal for "this exact Rithub credential belongs to an
// agent session" -- today that only exists client-side (`rit`'s own
// `RITHUB_AGENT_SESSION_ID` env var, which the server never sees), so a
// raw `git push`/`git push --force` with the same token completely
// bypasses the hold logic in packages/rithub-cli/src/push-approval.mjs.
//
// Fix: whenever `rit` runs ANY command with an agent session id set (see
// packages/rithub-cli/src/cli.mjs's best-effort call at the top of
// `main()`), it tells this service "this bearer token of mine belongs to
// agent session <id>" (`POST /approvals/api/agent-session/mark`, added in
// bin/start.mjs). Only a SHA-256 hash of the token is ever stored here --
// never the raw value -- same stance as apps/rithub-mcp's agent-tokens.json
// (`id = hashToken(token)`). apps/rithub-agent-gateway (the new git-smart-
// HTTP proxy in front of `git-receive-pack`, RIT-ACT gap 1) reads this same
// file read-only (same RITHUB_APPROVALS_DATA_DIR) to decide, for a RAW git
// push it is relaying, whether the presented token is agent-marked --
// closing the exact bypass this module exists for.
import {
  existsSync,
  mkdirSync,
  readFileSync,
  writeFileSync,
  renameSync,
  openSync,
  closeSync,
  unlinkSync,
  statSync,
  chmodSync,
} from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { createHash } from "node:crypto";

const DATA_DIR = process.env.RITHUB_APPROVALS_DATA_DIR || join(dirname(dirname(fileURLToPath(import.meta.url))), "data");
const STORE_PATH = join(DATA_DIR, "agent-session-tokens.json");
const LOCK_PATH = join(DATA_DIR, "agent-session-tokens.lock");
const LOCK_STALE_MS = 10_000;
const LOCK_WAIT_MS = 5_000;
// A mark is good for 30 days -- long enough to outlive any real agent
// session, short enough that a leaked old mark doesn't linger forever.
const MARK_TTL_MS = 30 * 24 * 3600_000;

function sleep(ms) {
  return new Promise((r) => setTimeout(r, ms));
}

export function hashToken(token) {
  return createHash("sha256").update(token, "utf8").digest("hex");
}

async function withLock(fn) {
  mkdirSync(DATA_DIR, { recursive: true });
  const deadline = Date.now() + LOCK_WAIT_MS;
  for (;;) {
    try {
      const fd = openSync(LOCK_PATH, "wx");
      writeFileSync(fd, String(process.pid));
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
      if (Date.now() > deadline) throw new Error("agent-session-tokens.lock: LOCK_TIMEOUT");
      await sleep(10 + Math.random() * 25);
    }
  }
  try {
    return await fn();
  } finally {
    try {
      unlinkSync(LOCK_PATH);
    } catch {
      /* already gone -- fine */
    }
  }
}

function readStore() {
  if (!existsSync(STORE_PATH)) return { version: 1, marks: {} };
  try {
    const raw = JSON.parse(readFileSync(STORE_PATH, "utf8"));
    if (!raw || typeof raw !== "object" || typeof raw.marks !== "object") return { version: 1, marks: {} };
    return raw;
  } catch {
    return { version: 1, marks: {} };
  }
}

function writeStore(store) {
  mkdirSync(DATA_DIR, { recursive: true });
  const tmp = `${STORE_PATH}.tmp.${process.pid}.${Date.now()}`;
  writeFileSync(tmp, JSON.stringify(store, null, 2) + "\n");
  renameSync(tmp, STORE_PATH);
  try {
    chmodSync(STORE_PATH, 0o600);
  } catch {
    /* best effort */
  }
}

/** Marks a token (by hash only) as belonging to an agent session. Called
 * with the caller's OWN bearer token -- there is no way to mark a token
 * you do not already possess, same trust boundary as everything else in
 * this service. Idempotent (re-marking just refreshes markedAt/expiresAt). */
export async function markAgentToken({ token, sessionId, login }) {
  if (!token) throw new Error("token is required.");
  if (!sessionId) throw new Error("session_id is required.");
  const id = hashToken(token);
  return withLock(() => {
    const store = readStore();
    store.marks[id] = {
      sessionId,
      login: login || null,
      markedAt: new Date().toISOString(),
      expiresAt: new Date(Date.now() + MARK_TTL_MS).toISOString(),
    };
    writeStore(store);
    return { marked: true, session_id: sessionId };
  });
}

/** Read-only check used by apps/rithub-agent-gateway (and by this service
 * itself) -- no lock needed for a read against the atomic-rename-written
 * file (a reader never sees a partial write). Never throws on a missing/
 * corrupt file -- "unknown token" is the safe default (treated as human). */
export function isAgentToken(token) {
  if (!token) return null;
  const id = hashToken(token);
  const store = readStore();
  const mark = store.marks[id];
  if (!mark) return null;
  if (new Date(mark.expiresAt).getTime() <= Date.now()) return null;
  return mark;
}
