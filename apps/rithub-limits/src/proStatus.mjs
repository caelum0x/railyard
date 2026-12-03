// Turns a Dodo payment into a real, login-keyed Pro/Free answer. Copied
// verbatim from apps/rithub-billing/src/proStatus.mjs (RIT-MON) -- see that
// file's header for the full lifecycle-timer/pro-users.json explanation.
// Used here only to decide which cap line to show (Pro = no push cap,
// Free = the published generous hourly cap); never writes this file.

import fs from "node:fs";

const DEFAULT_PRO_USERS_FILE = "/var/lib/rithub-lifecycle/pro-users.json";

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
    return {};
  }
}

/**
 * @param {string} login Rithub username (case-sensitive).
 * @param {string} [filePath] override, for local tests.
 * @returns {{ login: string, pro: boolean, status: string }}
 */
export function getProStatus(login, filePath = proUsersFile()) {
  const proUsers = readProUsers(filePath);
  const status = proUsers[login] || "free";
  return { login, pro: GRANTED_STATUSES.has(status), status };
}
