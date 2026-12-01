// Read-only view of apps/rithub-approvals's agent-session-tokens.json
// (same RITHUB_APPROVALS_DATA_DIR, same file, written by that service's
// `POST /approvals/api/agent-session/mark` route and
// src/agentSessionTokens.mjs). Deliberately NOT importing that module
// across apps (this codebase's existing no-shared-package-yet convention
// for small pm2 services on this box) -- this is a small, read-only copy
// of just the hashing + lookup half. Never writes the file; a missing/
// corrupt file just means "no marks yet" (every token is treated as
// human, the safe default -- this gateway can only ever ADD a hold,
// never remove the engine's own normal behavior).
import { existsSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { createHash } from "node:crypto";

const DATA_DIR = process.env.RITHUB_APPROVALS_DATA_DIR || join(dirname(dirname(fileURLToPath(import.meta.url))), "data");
const STORE_PATH = join(DATA_DIR, "agent-session-tokens.json");

function hashToken(token) {
  return createHash("sha256").update(token, "utf8").digest("hex");
}

/** Returns the mark record (`{sessionId, login, markedAt, expiresAt}`) for
 * a presented token, or `null` if it is unmarked, expired, or the ledger
 * doesn't exist yet. Re-reads the file on every call (no caching) --
 * these are rare, synchronous, local-disk reads on the hold-decision path
 * only (never on the byte-passthrough hot path for a human/unmarked
 * token, which never calls this at all). */
export function agentMarkFor(token) {
  if (!token) return null;
  if (!existsSync(STORE_PATH)) return null;
  let store;
  try {
    store = JSON.parse(readFileSync(STORE_PATH, "utf8"));
  } catch {
    return null;
  }
  const mark = store?.marks?.[hashToken(token)];
  if (!mark) return null;
  if (new Date(mark.expiresAt).getTime() <= Date.now()) return null;
  return mark;
}
