// Job bookkeeping for RIT-RET exports. One export runs at a time for the
// whole box (railyard-box's own standing rule: no heavy job unless
// load1 < 6 and nothing else is building -- `git clone --mirror` across
// every repo an account owns is exactly the kind of job that rule exists
// for), tracked in memory plus a small on-disk index so a restart doesn't
// orphan an already-finished archive or lose the record of who owns it.
import { existsSync, mkdirSync, readFileSync, writeFileSync, renameSync, rmSync, statSync } from "node:fs";
import { join } from "node:path";
import crypto from "node:crypto";
import os from "node:os";

const ARCHIVE_DIR = process.env.RITHUB_EXPORT_ARCHIVE_DIR || join(process.env.RITHUB_EXPORT_DATA_DIR || ".", "archives");
const INDEX_PATH = join(ARCHIVE_DIR, "index.json");
const LOAD1_CEILING = Number(process.env.RITHUB_EXPORT_LOAD1_CEILING || 6);

mkdirSync(ARCHIVE_DIR, { recursive: true });

function readIndex() {
  if (!existsSync(INDEX_PATH)) return { jobs: {} };
  try {
    const raw = JSON.parse(readFileSync(INDEX_PATH, "utf8"));
    return raw?.jobs ? raw : { jobs: {} };
  } catch {
    return { jobs: {} };
  }
}

function writeIndex(index) {
  const tmp = `${INDEX_PATH}.tmp.${process.pid}.${Date.now()}`;
  writeFileSync(tmp, JSON.stringify(index, null, 2) + "\n");
  renameSync(tmp, INDEX_PATH);
}

const inMemory = new Map(); // id -> { ...persisted fields, log: string[] }
let activeJobId = null;

export function archiveDir() {
  return ARCHIVE_DIR;
}

/** `true` if the box is too busy right now for a new heavy export job --
 * the standing railyard-box rule, read directly rather than assumed. */
export function boxTooBusy() {
  const load1 = os.loadavg()[0];
  return load1 >= LOAD1_CEILING;
}

export function hasActiveJob() {
  return activeJobId !== null;
}

export function createJob({ login, trigger }) {
  const id = crypto.randomBytes(8).toString("hex");
  const job = {
    id,
    login,
    trigger, // "manual" | "nightly"
    status: "queued",
    created_at: new Date().toISOString(),
    started_at: null,
    finished_at: null,
    archive_file: null,
    size_bytes: null,
    totals: null,
    error: null,
    log: [],
  };
  inMemory.set(id, job);
  persist(job);
  return job;
}

export function getJob(id) {
  return inMemory.get(id) || hydrateFromIndex(id);
}

function hydrateFromIndex(id) {
  const index = readIndex();
  const rec = index.jobs[id];
  if (!rec) return null;
  // Persisted jobs never carry the full in-memory log (kept small on
  // disk on purpose) -- a restart loses live log lines for a job that was
  // mid-run when it happened, which is an acceptable, documented gap for
  // a same-day build; the job's own `status` after a restart is corrected
  // to "failed" below by `reconcileOrphans`.
  const job = { ...rec, log: rec.log || [] };
  inMemory.set(id, job);
  return job;
}

function persist(job) {
  const index = readIndex();
  index.jobs[job.id] = {
    ...job,
    log: job.log.slice(-200), // keep the index file small; full log stays in-memory for a live job
  };
  writeIndex(index);
}

// Defense in depth, not the primary fix (that's exportJob.mjs's
// `gitAuthEnv` -- the token never reaches argv/an error message in the
// first place now): scrub anything that still looks like a bearer/PAT
// value before it is ever written into a log line this service persists
// to disk and serves back through `/export/api/jobs`. Matches the engine's
// `token <...>`/`Authorization: token <...>` header shape and the
// engine's own raw access-token/PAT character set (alnum, `_`, `-`, `.`),
// 20+ chars -- long enough to never catch a real word, short enough to
// never miss the thing it exists to catch.
const TOKEN_LEAK_RE = /((?:authorization\s*:\s*)?(?:token|bearer)\s+)[A-Za-z0-9_.-]{20,}/gi;
function redact(line) {
  return String(line).replace(TOKEN_LEAK_RE, "$1[redacted]");
}

export function appendLog(id, line) {
  const job = inMemory.get(id);
  if (!job) return;
  job.log.push(`[${new Date().toISOString()}] ${redact(line)}`);
  if (job.log.length > 2000) job.log.splice(0, job.log.length - 2000);
}

export function markRunning(id) {
  const job = inMemory.get(id);
  if (!job) return;
  job.status = "running";
  job.started_at = new Date().toISOString();
  activeJobId = id;
  persist(job);
}

export function markDone(id, { archiveFile, sizeBytes, totals }) {
  const job = inMemory.get(id);
  if (!job) return;
  job.status = "done";
  job.finished_at = new Date().toISOString();
  job.archive_file = archiveFile;
  job.size_bytes = sizeBytes;
  job.totals = totals;
  if (activeJobId === id) activeJobId = null;
  persist(job);
}

export function markFailed(id, error) {
  const job = inMemory.get(id);
  if (!job) return;
  job.status = "failed";
  job.finished_at = new Date().toISOString();
  job.error = String(error?.message || error);
  if (activeJobId === id) activeJobId = null;
  persist(job);
}

/** Jobs for one login, newest first -- the export page's own "past
 * exports" list. */
export function jobsForLogin(login) {
  const index = readIndex();
  return Object.values(index.jobs)
    .filter((j) => j.login === login)
    .sort((a, b) => (a.created_at < b.created_at ? 1 : -1));
}

/** Deletes archive files (and their index rows) older than
 * `retentionDays` -- the nightly copy's own stated retention, and applied
 * to every export (manual or nightly) alike so disk never grows
 * unbounded. Returns how many were pruned. */
export function pruneOlderThan(retentionDays) {
  const cutoff = Date.now() - retentionDays * 24 * 3600_000;
  const index = readIndex();
  let pruned = 0;
  for (const [id, job] of Object.entries(index.jobs)) {
    if (job.status !== "done" || !job.created_at) continue;
    if (new Date(job.created_at).getTime() >= cutoff) continue;
    if (job.archive_file) {
      const full = join(ARCHIVE_DIR, job.archive_file);
      try {
        if (existsSync(full)) rmSync(full);
      } catch {
        /* best effort */
      }
    }
    delete index.jobs[id];
    inMemory.delete(id);
    pruned++;
  }
  if (pruned) writeIndex(index);
  return pruned;
}

/** Called once at startup: a job still marked "queued"/"running" in the
 * on-disk index after a restart was orphaned by that restart (this
 * process is the only writer) -- correct it to "failed" rather than
 * leaving a phantom in-progress job the UI would wait on forever. */
export function reconcileOrphans() {
  const index = readIndex();
  let changed = false;
  for (const job of Object.values(index.jobs)) {
    if (job.status === "queued" || job.status === "running") {
      job.status = "failed";
      job.error = "interrupted by a service restart";
      job.finished_at = new Date().toISOString();
      changed = true;
    }
  }
  if (changed) writeIndex(index);
}

export function archiveFullPath(relFile) {
  return join(ARCHIVE_DIR, relFile);
}

export function archiveSize(relFile) {
  try {
    return statSync(join(ARCHIVE_DIR, relFile)).size;
  } catch {
    return null;
  }
}
