// Turns a Dodo Team-plan payment into a real, login-keyed seat answer.
//
// rithub-billing only knows "who paid" (data/entitlements.json). The
// rithub-lifecycle timer (every 15 min, ../rithub-lifecycle/rithub_team.py)
// is the piece that creates the real "<login>-team" org, enforces the real
// 5-seat cap on it, and writes the result here as
// `${RITHUB_TEAM_ORGS_FILE}`: `{ "<login>": { org, status, seatsUsed,
// seatCap, updatedAt } }`. This module is the one place that reads that
// file, so a login that never paid for Team answers the same honest way as
// one whose org hasn't been created yet: not Team.
//
// Never read entitlements.json directly by login -- it has no login field,
// only Dodo customer/email.

import fs from "node:fs";

const DEFAULT_TEAM_ORGS_FILE = "/var/lib/rithub-lifecycle/team-orgs.json";

function teamOrgsFile() {
  return process.env.RITHUB_TEAM_ORGS_FILE || DEFAULT_TEAM_ORGS_FILE;
}

function readTeamOrgs(filePath) {
  try {
    const raw = fs.readFileSync(filePath, "utf8");
    const parsed = JSON.parse(raw);
    return parsed && typeof parsed === "object" && !Array.isArray(parsed) ? parsed : {};
  } catch {
    // File not written yet (lifecycle timer hasn't run once, or genuinely
    // nobody is on Team yet) -- everyone reads as not-Team. Never throw
    // from here; a missing file must not take /billing/status down with it.
    return {};
  }
}

/**
 * @param {string} login Rithub username (case-sensitive, matches
 *   rithub_team.py's key exactly, no normalization here).
 * @param {string} [filePath] override, for local tests.
 * @returns {{ team: boolean, org?: string, seatsUsed?: number, seatCap?: number,
 *   status?: string, overCap?: boolean, overCapSince?: number|null,
 *   graceDeadline?: number|null, blocked?: boolean }}
 */
export function getTeamStatus(login, filePath = teamOrgsFile()) {
  const orgs = readTeamOrgs(filePath);
  const entry = orgs[login];
  if (!entry) return { team: false };
  return {
    team: entry.status === "active",
    org: entry.org,
    seatsUsed: entry.seatsUsed,
    seatCap: entry.seatCap,
    status: entry.status,
    // Warn + 7-day grace (owner decision 2026-12-03): over cap never
    // removes an existing member -- see rithub_team.py's check_seat_cap.
    overCap: !!entry.overCap,
    overCapSince: entry.overCapSince ?? null,
    graceDeadline: entry.graceDeadline ?? null,
    blocked: !!entry.blocked,
  };
}

/** Owner-admin view: the full login -> org/seats map, as last written. */
export function listTeamOrgs(filePath = teamOrgsFile()) {
  return readTeamOrgs(filePath);
}
