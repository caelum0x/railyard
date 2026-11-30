// Per-login record of the last "enable protection" run, so /protect/status
// can answer instantly without re-walking every repo on every page load.
// File-based JSON, same convention as apps/rithub-billing/src/store.mjs
// (RIT-MON) -- no database dependency for a service this small.

import fs from "node:fs";
import path from "node:path";

const DATA_DIR = process.env.RITHUB_OUTAGE_PROTECT_DATA_DIR || new URL("../data/", import.meta.url).pathname;
const STATE_FILE = path.join(DATA_DIR, "protect-status.json");

function readState() {
  try {
    return JSON.parse(fs.readFileSync(STATE_FILE, "utf8"));
  } catch {
    return { users: {} };
  }
}

function writeState(state) {
  fs.mkdirSync(DATA_DIR, { recursive: true });
  const tmp = `${STATE_FILE}.tmp-${process.pid}`;
  fs.writeFileSync(tmp, JSON.stringify(state, null, 2));
  fs.renameSync(tmp, STATE_FILE);
}

/**
 * @param {string} login
 * @param {{repos: Array<{name: string, status: string, error?: string}>}} result
 */
export function recordRun(login, result) {
  const state = readState();
  state.users = state.users || {};
  state.users[login] = {
    ...result,
    updatedAt: new Date().toISOString(),
  };
  writeState(state);
  return state.users[login];
}

export function getStatus(login) {
  const state = readState();
  return state.users?.[login] || null;
}
