// RIT-ACT gap 1 (2026-12-01): server-side enforcement needs a durable,
// server-visible signal for "this exact Rithub credential belongs to an
// agent session" -- today that only exists client-side (`rit`'s own
// `RITHUB_AGENT_SESSION_ID` env var, which the server never sees), so a
// raw `git push`/`git push --force` with the same token completely
// bypasses the hold logic in packages/rithub-cli/src/push-approval.mjs.
//
// Fix (first pass): whenever `rit` runs ANY command with an agent session
// id set (see packages/rithub-cli/src/cli.mjs's best-effort call at the
// top of `main()`), it tells this service "this bearer token of mine
// belongs to agent session <id>" (`POST /approvals/api/agent-session/mark`,
// in bin/start.mjs). Only a SHA-256 hash of the token is ever stored here
// -- never the raw value -- same stance as apps/rithub-mcp's agent-tokens.json
// (`id = hashToken(token)`). apps/rithub-agent-gateway (the git-smart-HTTP
// proxy in front of `git-receive-pack`) reads this same file read-only
// (same RITHUB_APPROVALS_DATA_DIR) to decide, for a RAW git push it is
// relaying, whether the presented token is agent-marked.
//
// Gap found in that first pass, closed here (2026-12-01, third pass,
// "enforced, not opt-in"): the mark above is entirely VOLUNTARY and
// happens at first *use* -- a token minted for an agent that is handed
// straight to a plain `git` (never run through `rit` even once) was never
// marked at all, so a raw `git push --force` with it sailed straight
// through the gateway as if it were human. Fix: mark at ISSUANCE instead.
// `apps/rithub-device-auth` (the `rit login` / `/device` browser sign-in)
// and `apps/rithub-approvals`'s new "New agent token" button
// (`/approvals/agent-tokens/new`, bin/start.mjs) both call `markAgentToken`
// the moment a token is minted -- `source: "device-login"` / `source:
// "new-agent-token"` below -- before that credential is ever used for
// anything, `rit` or otherwise. `revokeMarkForLogin` below is the matching
// one-click "no" for the token-settings panel: it cannot un-mint the real
// credential (this service holds no admin/delete power over the engine's
// own tokens -- see apps/rithub-approvals's README "Why no stored admin
// token"), but it makes apps/rithub-agent-gateway reject every push that
// credential makes from then on, which is the one enforcement surface
// this whole feature is about.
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
import { pushesThisHourFor, validateCapPerHour, DEFAULT_CAP_PER_HOUR } from "./pushCapUsage.mjs";

const DATA_DIR = process.env.RITHUB_APPROVALS_DATA_DIR || join(dirname(dirname(fileURLToPath(import.meta.url))), "data");
const STORE_PATH = join(DATA_DIR, "agent-session-tokens.json");
const LOCK_PATH = join(DATA_DIR, "agent-session-tokens.lock");
const LOCK_STALE_MS = 10_000;
const LOCK_WAIT_MS = 5_000;
// A `rit`-runtime session mark is good for 30 days -- long enough to
// outlive any real agent session, short enough that a leaked old mark
// doesn't linger forever.
const MARK_TTL_MS = 30 * 24 * 3600_000;
// An issuance-time mark (device-login / new-agent-token) outlives a
// session mark on purpose -- it has to cover the real credential's own
// life, not a CLI invocation's. The engine's own OAuth2 access tokens are
// currently 30 days (`ACCESS_TOKEN_EXPIRATION_TIME`, bumped 2026-12-01);
// 90 days gives headroom without being "forever" -- a token re-marks
// itself with a fresh window every time `rit` runs it anyway (see the
// merge rule in `markAgentToken` below).
export const ISSUANCE_MARK_TTL_MS = 90 * 24 * 3600_000;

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

/** Marks a token (by hash only) as agent-attributed. Called with the
 * caller's OWN bearer token -- there is no way to mark a token you do not
 * already possess, same trust boundary as everything else in this
 * service. Two shapes, both idempotent (re-marking refreshes
 * markedAt/expiresAt):
 *   - session mark (existing, `rit`'s own best-effort runtime call):
 *     `{ token, sessionId, login }` -- `source` defaults `"rit-session"`,
 *     ttl 30 days.
 *   - issuance mark (new, 2026-12-01 "enforced, not opt-in" pass):
 *     `{ token, login, source: "device-login" | "new-agent-token" }`, no
 *     `sessionId` -- ttl `ISSUANCE_MARK_TTL_MS` (90 days).
 * A re-mark never shortens an existing mark's expiry, never demotes an
 * issuance mark back to a plain session mark's `source`, and never
 * silently un-revokes a mark a human already revoked (see
 * `revokeMarkForLogin`) -- each of those would weaken a stronger
 * guarantee that already existed, which this function only ever adds to. */
export async function markAgentToken({ token, sessionId = null, login, source = "rit-session", ttlMs } = {}) {
  if (!token) throw new Error("token is required.");
  if (!sessionId && source === "rit-session") throw new Error("session_id is required for a session mark.");
  const effectiveTtlMs = ttlMs ?? (source === "rit-session" ? MARK_TTL_MS : ISSUANCE_MARK_TTL_MS);
  const id = hashToken(token);
  return withLock(() => {
    const store = readStore();
    const existing = store.marks[id];
    const nowIso = new Date().toISOString();
    const newExpiresAt = new Date(Date.now() + effectiveTtlMs).toISOString();
    const ISSUANCE_SOURCES = new Set(["device-login", "new-agent-token"]);
    store.marks[id] = {
      sessionId: sessionId ?? existing?.sessionId ?? null,
      login: login || existing?.login || null,
      source: existing && ISSUANCE_SOURCES.has(existing.source) ? existing.source : source,
      markedAt: existing?.markedAt || nowIso,
      lastSeenAt: nowIso,
      expiresAt: existing && existing.expiresAt > newExpiresAt ? existing.expiresAt : newExpiresAt,
      revoked: Boolean(existing?.revoked), // a re-mark can never un-revoke
    };
    writeStore(store);
    return { marked: true, session_id: sessionId, source: store.marks[id].source };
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

/** For the token-settings panel (apps/rithub-server's `applications.tmpl`
 * override): every live (unexpired) mark belonging to one login, with
 * only a short, non-reversible id (first 10 hex chars of the mark's own
 * hash -- never the raw token, never the full hash) so the browser has
 * something to act on without this service ever handing back anything
 * that could re-derive the real credential.
 *
 * Idea #6 ("Agent Token Scoped Caps Dashboard", 2026-12-03) extends this
 * with the real enforcement numbers for each token: `cap_per_hour` (the
 * per-token override this file stores, `null` if none was ever set --
 * the gateway then falls back to its own global default) and
 * `pushes_this_hour`, read live (not cached) from
 * apps/rithub-agent-gateway's own ledger via `pushesThisHourFor` (the
 * same `id` -- the full hash -- this function already has in hand before
 * truncating it to `short_id`, so the lookup is exact, not a prefix
 * guess). A revoked token can never push again (see bin/start.mjs's
 * revoked-token check), so its usage is always reported as 0 rather than
 * whatever it did before revocation. */
export function listMarksForLogin(login) {
  if (!login) return [];
  const store = readStore();
  const now = Date.now();
  const out = [];
  for (const [id, mark] of Object.entries(store.marks)) {
    if (mark.login !== login) continue;
    if (new Date(mark.expiresAt).getTime() <= now) continue;
    const revoked = Boolean(mark.revoked);
    const capPerHour = Number(mark.capPerHour) > 0 ? Number(mark.capPerHour) : null;
    out.push({
      short_id: id.slice(0, 10),
      source: mark.source || "rit-session",
      session_id: mark.sessionId || null,
      marked_at: mark.markedAt,
      expires_at: mark.expiresAt,
      revoked,
      cap_per_hour: capPerHour,
      effective_cap_per_hour: capPerHour ?? DEFAULT_CAP_PER_HOUR,
      pushes_this_hour: revoked ? 0 : pushesThisHourFor(id),
    });
  }
  out.sort((a, b) => (a.marked_at < b.marked_at ? 1 : -1));
  return out;
}

/** One-click "set my own cap" from the token-settings panel (idea #6).
 * Scoped to `login` exactly like `revokeMarkForLogin` above -- the short
 * id is only ever matched against marks the caller's own login owns.
 * Validates with the same bounds `pushCapUsage.mjs` documents
 * (10..5000/hour) before writing anything; a revoked token can't have its
 * cap changed (there's nothing left to cap -- it's rejected outright).
 * Returns `{ ok: true, cap_per_hour }` or `{ ok: false, error, status }`. */
export async function setCapForLogin({ login, shortId, capPerHour }) {
  if (!login || !shortId) return { ok: false, error: "missing agent token id.", status: 400 };
  const validated = validateCapPerHour(capPerHour);
  if (!validated.ok) return { ok: false, error: validated.error, status: 400 };
  return withLock(() => {
    const store = readStore();
    let found = null;
    for (const [id, mark] of Object.entries(store.marks)) {
      if (mark.login === login && id.startsWith(shortId)) {
        found = mark;
        break;
      }
    }
    if (!found) return { ok: false, error: "no such agent token.", status: 404 };
    if (new Date(found.expiresAt).getTime() <= Date.now()) return { ok: false, error: "no such agent token.", status: 404 };
    if (found.revoked) return { ok: false, error: "this agent token was revoked -- there is nothing left to cap.", status: 409 };
    found.capPerHour = validated.value;
    writeStore(store);
    return { ok: true, cap_per_hour: validated.value };
  });
}

/** One-click revoke from the token-settings panel. Scoped to `login` --
 * the short id alone is a 40-bit prefix, cheap to search for, but only
 * ever matched against marks the caller's own login owns, so there is no
 * way to revoke a stranger's token by guessing/colliding a prefix. Sets
 * `revoked: true` (never deletes the row -- apps/rithub-agent-gateway
 * needs to keep seeing it to keep rejecting that credential's pushes).
 * Returns `true` if a matching, not-yet-revoked mark was found. */
export async function revokeMarkForLogin({ login, shortId }) {
  if (!login || !shortId) return false;
  return withLock(() => {
    const store = readStore();
    let found = false;
    for (const [id, mark] of Object.entries(store.marks)) {
      if (mark.login === login && id.startsWith(shortId) && !mark.revoked) {
        mark.revoked = true;
        mark.revokedAt = new Date().toISOString();
        found = true;
      }
    }
    if (found) writeStore(store);
    return found;
  });
}
