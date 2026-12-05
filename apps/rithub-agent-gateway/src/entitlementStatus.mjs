// RIT-MON (2026-12-05): the one real question this gateway needs answered
// before it caps a push -- "does rithub.dev/pricing promise this login an
// unlimited push cap today". The pricing page is explicit: Free gets "up
// to 500 pushes/day per repo and 2,000 commits/day per account"; "Pro,
// Team, and Enterprise: no push or commit limit at all." Nothing in this
// codebase read that promise back before this file existed --
// pushCapLedger.mjs capped every agent-marked token the same way whether
// or not its login had ever paid.
//
// Read-only copy of the same two small lookups apps/rithub-billing already
// has (src/proStatus.mjs, src/teamStatus.mjs) -- same no-shared-package-
// yet convention this directory's own agentLedger.mjs already follows for
// apps/rithub-approvals's store. Never writes either file; a missing or
// corrupt file just means "not Pro, not Team" (the safe default -- this
// can only ever ADD the push cap back, never remove it from someone who
// hasn't actually paid).
import { existsSync, readFileSync } from "node:fs";

const DEFAULT_PRO_USERS_FILE = "/var/lib/rithub-lifecycle/pro-users.json";
const DEFAULT_TEAM_ORGS_FILE = "/var/lib/rithub-lifecycle/team-orgs.json";

// Only "active" means the pricing page's promise is actually in force --
// "revoked"/"on_hold" (cancelled, expired, failed, a stalled renewal) read
// as Free, same stance apps/rithub-billing/src/proStatus.mjs takes.
const PRO_GRANTED_STATUSES = new Set(["active"]);

function proUsersFile() {
  return process.env.RITHUB_PRO_USERS_FILE || DEFAULT_PRO_USERS_FILE;
}

function teamOrgsFile() {
  return process.env.RITHUB_TEAM_ORGS_FILE || DEFAULT_TEAM_ORGS_FILE;
}

function readJsonObject(filePath) {
  try {
    if (!existsSync(filePath)) return {};
    const parsed = JSON.parse(readFileSync(filePath, "utf8"));
    return parsed && typeof parsed === "object" && !Array.isArray(parsed) ? parsed : {};
  } catch {
    // Lifecycle timer hasn't written this file yet, or it's briefly mid-
    // rewrite -- never throw from the push-receive hot path over it.
    return {};
  }
}

/** @returns {boolean} true if `login` has an active recurring Pro plan. */
function isProLogin(login) {
  const proUsers = readJsonObject(proUsersFile());
  return PRO_GRANTED_STATUSES.has(proUsers[login]);
}

/** @returns {boolean} true if `login` is the owner OR a counted member
 *  (`entry.members`, written by apps/rithub-lifecycle/rithub_team.py's
 *  run_team_pass) of an active, non-blocked Team org. A member who was
 *  removed for joining after a seat-cap grace deadline is never in that
 *  list (rithub_team.py's own enforcement), so this never grants Team
 *  pushing to someone the seat cap has already shut out -- but a member
 *  present at the moment the cap was exceeded keeps it forever, same
 *  "never auto-remove an existing member" rule the seat cap itself uses. */
function isTeamLogin(login) {
  const teamOrgs = readJsonObject(teamOrgsFile());
  for (const entry of Object.values(teamOrgs)) {
    if (!entry || entry.status !== "active") continue;
    if (entry.login === login) return true;
    if (Array.isArray(entry.members) && entry.members.includes(login)) return true;
  }
  return false;
}

/**
 * @param {string|null} login Rithub username the presented token's
 *   agent-session mark resolved to (`mark.login`), or null/undefined for
 *   an unattributed token (callers should treat that as not-unlimited --
 *   this function returns false either way, the safe default).
 * @returns {{ login: string|null, pro: boolean, team: boolean, unlimited: boolean }}
 */
export function getPlanStatus(login) {
  if (!login) return { login: null, pro: false, team: false, unlimited: false };
  const pro = isProLogin(login);
  const team = pro ? false : isTeamLogin(login);
  return { login, pro, team, unlimited: pro || team };
}
