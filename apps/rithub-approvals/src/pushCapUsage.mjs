// RIT-ACT/RIT-MON idea #6 ("Agent Token Scoped Caps Dashboard", 2026-12-03):
// read-only cross-app view of apps/rithub-agent-gateway's own
// push-cap-ledger.json (RITHUB_AGENT_GATEWAY_DATA_DIR, written by
// src/pushCapLedger.mjs's recordPushAndCheckCap -- never by this file).
// Same convention this app already uses the other direction (agentLedger.mjs
// in rithub-agent-gateway reads THIS app's agent-session-tokens.json
// read-only): small, duplicated read-only logic kept in sync by comment,
// not a shared package (this codebase's existing no-shared-package-yet
// convention for small pm2 services on this box).
//
// Both files hash the exact same raw token with the exact same algorithm
// (SHA-256 hex, see hashToken() in both agentSessionTokens.mjs and
// pushCapLedger.mjs), so a mark's own `id` (the full hash, the key this
// file's own store already iterates by in listMarksForLogin) is also the
// right lookup key into the gateway's ledger -- no new ids, no new hashing
// here.
//
// Fails to 0/the documented default on any read error (missing file,
// corrupt JSON, wrong path) -- this module only ever feeds a *display*,
// never a decision that could hold or drop a real push.
import { existsSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const SELF_APP_DIR = dirname(dirname(fileURLToPath(import.meta.url))); // apps/rithub-approvals
// Sibling-directory default (apps/rithub-agent-gateway/data) matches this
// repo's own on-disk layout; railyard-box overrides both services' data
// dirs explicitly to /var/lib/<service>/ via their own ecosystem.config.cjs
// env blocks, so in production this env var is what actually gets read.
const DEFAULT_GATEWAY_DATA_DIR = join(dirname(SELF_APP_DIR), "rithub-agent-gateway", "data");
const DATA_DIR = process.env.RITHUB_AGENT_GATEWAY_DATA_DIR || DEFAULT_GATEWAY_DATA_DIR;
const STORE_PATH = join(DATA_DIR, "push-cap-ledger.json");

// Keep in sync with apps/rithub-agent-gateway/src/pushCapLedger.mjs's own
// WINDOW_MS/DEFAULT_CAP_PER_HOUR -- both are the enforcement truth, this
// file only mirrors them for an honest display (a mismatch here would show
// a wrong number, never change what's actually enforced).
export const WINDOW_MS = 3600_000;
export const DEFAULT_CAP_PER_HOUR = Number(process.env.RITHUB_AGENT_PUSH_CAP_PER_HOUR) > 0 ? Number(process.env.RITHUB_AGENT_PUSH_CAP_PER_HOUR) : 500;

// Sane bounds for a per-token override (idea #6): generous enough that a
// real busy agent is never the reason to raise it past the ceiling, tight
// enough on the floor that "set my own cap to 999999" can't silently become
// "no cap" through this dashboard -- the global default (above) stays the
// one place a true unlimited policy would be expressed, not a per-token row.
export const MIN_CAP_PER_HOUR = 10;
export const MAX_CAP_PER_HOUR = 5000;

/** Pushes recorded for one token (by its full SHA-256 hash id, same `id`
 * listMarksForLogin already computes) within the current rolling hour.
 * Returns 0 for an id the ledger has never seen (a token that has never
 * pushed yet, or a read error) -- never throws. */
export function pushesThisHourFor(fullHashId) {
  if (!fullHashId || !existsSync(STORE_PATH)) return 0;
  try {
    const store = JSON.parse(readFileSync(STORE_PATH, "utf8"));
    const arr = Array.isArray(store?.[fullHashId]) ? store[fullHashId] : [];
    const now = Date.now();
    return arr.filter((ts) => typeof ts === "number" && now - ts < WINDOW_MS).length;
  } catch {
    return 0;
  }
}

/** Validates a cap value a human typed into the dashboard. Returns
 * `{ ok: true, value }` or `{ ok: false, error }` -- never throws, so a
 * caller can always respond with a clear 400 instead of a 500. */
export function validateCapPerHour(raw) {
  const value = Number(raw);
  if (!Number.isFinite(value) || !Number.isInteger(value) || value < MIN_CAP_PER_HOUR || value > MAX_CAP_PER_HOUR) {
    return { ok: false, error: `cap_per_hour must be a whole number between ${MIN_CAP_PER_HOUR} and ${MAX_CAP_PER_HOUR}.` };
  }
  return { ok: true, value };
}
