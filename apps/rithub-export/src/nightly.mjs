// RIT-RET's "at least a nightly archive kept for 7 days on our side"
// half (the task's other option -- an opt-in copy pushed to the user's
// OWN storage target -- needs that user's own S3/rsync/etc. credentials,
// which is a real, separate integration this same-day pass documents but
// does not build; see this file's bottom and plans/railyard.md). Opt-in
// per login, stored next to the job index; a sweep once every 24h runs a
// real export for everyone opted in, using their own stored OAuth token
// (apps/rithub-export/src/oauthTokenStore.mjs) -- never a shared/admin
// credential, same stance as the manual path.
import { existsSync, mkdirSync, readFileSync, writeFileSync, renameSync } from "node:fs";
import { join } from "node:path";
import * as jobStore from "./jobStore.mjs";
import * as runner from "./runner.mjs";
import { tokenForLogin, allLoginsWithToken } from "./oauthTokenStore.mjs";

const DATA_DIR = process.env.RITHUB_EXPORT_DATA_DIR || ".";
const OPT_IN_PATH = join(DATA_DIR, "nightly-opt-in.json");
const RETENTION_DAYS = Number(process.env.RITHUB_EXPORT_NIGHTLY_RETENTION_DAYS || 7);
const SWEEP_INTERVAL_MS = 24 * 3600_000;

function readOptIns() {
  if (!existsSync(OPT_IN_PATH)) return {};
  try {
    return JSON.parse(readFileSync(OPT_IN_PATH, "utf8")) || {};
  } catch {
    return {};
  }
}

function writeOptIns(data) {
  mkdirSync(DATA_DIR, { recursive: true });
  const tmp = `${OPT_IN_PATH}.tmp.${process.pid}.${Date.now()}`;
  writeFileSync(tmp, JSON.stringify(data, null, 2) + "\n");
  renameSync(tmp, OPT_IN_PATH);
}

export function isOptedIn(login) {
  return Boolean(readOptIns()[login]);
}

export function setOptIn(login, enabled) {
  const data = readOptIns();
  if (enabled) data[login] = { enabled: true, since: data[login]?.since || new Date().toISOString() };
  else delete data[login];
  writeOptIns(data);
  return enabled;
}

/** One pass: every opted-in login with a usable stored token gets one
 * export job, one at a time (same box-wide single-flight rule as a
 * manual request), skipped (not queued) while the box is busy -- a
 * skipped login just gets picked up on the next sweep rather than piling
 * up a backlog. Prunes archives older than `RITHUB_EXPORT_NIGHTLY_RETENTION_DAYS`
 * (every archive, manual or nightly, not just nightly ones) every pass. */
export async function runNightlySweepOnce(log = console.log) {
  const logins = Object.keys(readOptIns()).filter((l) => readOptIns()[l]?.enabled);
  log(`rithub-export nightly sweep: ${logins.length} opted-in login(s)`);
  for (const login of logins) {
    if (jobStore.hasActiveJob() || jobStore.boxTooBusy()) {
      log(`rithub-export nightly sweep: box busy, deferring ${login} to next sweep`);
      continue;
    }
    const token = tokenForLogin(login);
    if (!token) {
      log(`rithub-export nightly sweep: ${login} opted in but has no stored token (never authorized?), skipping`);
      continue;
    }
    const job = jobStore.createJob({ login, trigger: "nightly" });
    log(`rithub-export nightly sweep: running ${job.id} for ${login}`);
    await runner.executeJob(job, { token });
  }
  const pruned = jobStore.pruneOlderThan(RETENTION_DAYS);
  if (pruned) log(`rithub-export nightly sweep: pruned ${pruned} archive(s) older than ${RETENTION_DAYS}d`);
}

let timer = null;
export function startNightlySweepTimer() {
  if (timer) return;
  timer = setInterval(() => {
    runNightlySweepOnce().catch((err) => console.error("rithub-export nightly sweep failed:", err));
  }, SWEEP_INTERVAL_MS);
  timer.unref?.();
}

// Opt-in-to-own-storage-target (e.g. the user's own S3 bucket or rsync
// target) is NOT built this pass -- it needs that user's own credentials,
// which is a real secrets-handling surface (encryption at rest, a form
// to collect them, a per-target uploader) this same-day build doesn't
// cover. `setOptIn`/`isOptedIn` above are the "kept 7 days on our side"
// half the task's "at least" clause asks for; a future pass can add a
// `storage_target` field to the opt-in record and an uploader step at
// the end of `runNightlySweepOnce` without touching anything else here.
