// Turns a Dodo payment into a real, login-keyed Pro/Free answer.
//
// rithub-billing only knows "who paid" (data/entitlements.json, keyed by
// Dodo customer_id/email). The rithub-lifecycle timer (every 15 min,
// ../rithub-lifecycle/rithub_pro.py) is the piece that already matches a
// payer's email to a Rithub login and writes the result to
// `${RITHUB_PRO_USERS_FILE}` as `{ "<login>": "active"|"revoked"|"on_hold" }`.
// This module is the one place that reads that file, so a login that never
// paid, a login tied to a cancelled subscription, and a login with no
// matching payment at all all answer the same honest way: not Pro.
//
// Never read entitlements.json directly by login -- it has no login field,
// only Dodo customer/email.

import fs from "node:fs";

const DEFAULT_PRO_USERS_FILE = "/var/lib/rithub-lifecycle/pro-users.json";

// Only "active" grants Pro. "revoked" and "on_hold" are real states the
// lifecycle pass writes (cancelled/expired/failed, and a stalled renewal)
// and must read as Free, not as an error or as still-Pro.
const GRANTED_STATUSES = new Set(["active"]);

function proUsersFile() {
  return process.env.RITHUB_PRO_USERS_FILE || DEFAULT_PRO_USERS_FILE;
}

function readProUsers(filePath) {
  try {
    const raw = fs.readFileSync(filePath, "utf8");
    const parsed = JSON.parse(raw);
    return parsed && typeof parsed === "object" && !Array.isArray(parsed) ? parsed : {};
  } catch {
    // File not written yet (lifecycle timer hasn't run once, or genuinely
    // nobody is Pro yet) -- everyone reads as Free. Never throw from here;
    // a missing file must not take the checkout/webhook routes down with it.
    return {};
  }
}

/**
 * @param {string} login Rithub username (the engine logins are case-sensitive on
 *   this box; match rithub_pro.py's key exactly, no normalization here).
 * @param {string} [filePath] override, for local tests.
 * @returns {{ login: string, pro: boolean, status: string }}
 */
export function getProStatus(login, filePath = proUsersFile()) {
  const proUsers = readProUsers(filePath);
  const status = proUsers[login] || "free";
  return { login, pro: GRANTED_STATUSES.has(status), status };
}

/** Owner-admin view: the full login -> status map, as last written. */
export function listProUsers(filePath = proUsersFile()) {
  return readProUsers(filePath);
}
