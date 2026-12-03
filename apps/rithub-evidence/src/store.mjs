// File-backed evidence ledger, one JSON file per repo
// (`<DATA_DIR>/<owner>/<repo>.json`). Same atomic O_CREAT|O_EXCL lock-file
// pattern already proven in this monorepo (apps/rithub-approvals's
// src/store.mjs, ai-knowledges/agent-harness's repo-claim-ledger.mjs) --
// kept dependency-free (no sqlite/Postgres client) for this service's
// first real pass, same choice every sibling rithub-* pm2 service makes.
// Bounded two ways (task scope's "storage ... with bounds"): at most
// RITHUB_EVIDENCE_MAX_PER_COMMIT entries kept per commit (oldest dropped
// first), and the whole per-repo file capped at
// RITHUB_EVIDENCE_MAX_REPO_FILE_BYTES (oldest entries across the repo
// dropped first, regardless of which commit they belong to) -- a runaway
// reporting loop against one repo can never grow this file without
// bound.
import { existsSync, mkdirSync, readFileSync, writeFileSync, renameSync, openSync, closeSync, unlinkSync, statSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { randomBytes } from "node:crypto";

const DATA_DIR = process.env.RITHUB_EVIDENCE_DATA_DIR || join(dirname(dirname(fileURLToPath(import.meta.url))), "data");
const MAX_PER_COMMIT = Number(process.env.RITHUB_EVIDENCE_MAX_PER_COMMIT || 50);
const MAX_REPO_FILE_BYTES = Number(process.env.RITHUB_EVIDENCE_MAX_REPO_FILE_BYTES || 10 * 1024 * 1024);
const LOCK_STALE_MS = 10_000;
const LOCK_WAIT_MS = 5_000;

function safeName(value) {
  // Repo/owner names are already validated by the caller against the
  // engine's own NAME_RE before reaching here; this is a second,
  // defense-in-depth guard against anything that could escape DATA_DIR
  // via a path segment (`..`, `/`) ever reaching a filesystem path.
  return String(value).replace(/[^A-Za-z0-9._-]/g, "_");
}

function repoFilePath(owner, repo) {
  return join(DATA_DIR, safeName(owner), `${safeName(repo)}.json`);
}

function sleep(ms) {
  return new Promise((r) => setTimeout(r, ms));
}

async function withLock(lockPath, fn) {
  mkdirSync(dirname(lockPath), { recursive: true });
  const deadline = Date.now() + LOCK_WAIT_MS;
  for (;;) {
    try {
      const fd = openSync(lockPath, "wx");
      writeFileSync(fd, String(process.pid));
      closeSync(fd);
      break;
    } catch (err) {
      if (err.code !== "EEXIST") throw err;
      try {
        if (Date.now() - statSync(lockPath).mtimeMs > LOCK_STALE_MS) {
          unlinkSync(lockPath);
          continue;
        }
      } catch {
        continue;
      }
      if (Date.now() > deadline) throw new Error("rithub-evidence lock: LOCK_TIMEOUT");
      await sleep(10 + Math.random() * 25);
    }
  }
  try {
    return await fn();
  } finally {
    try {
      unlinkSync(lockPath);
    } catch {
      /* already gone -- fine */
    }
  }
}

function readRepoFile(path) {
  if (!existsSync(path)) return { version: 1, commits: {} };
  try {
    const raw = JSON.parse(readFileSync(path, "utf8"));
    if (!raw || typeof raw !== "object" || typeof raw.commits !== "object") return { version: 1, commits: {} };
    return raw;
  } catch {
    // A corrupt ledger must never block every future write -- start
    // clean rather than throwing (same stance as approvals/store.mjs).
    return { version: 1, commits: {} };
  }
}

function writeRepoFileAtomic(path, data) {
  mkdirSync(dirname(path), { recursive: true });
  const tmpPath = `${path}.tmp-${randomBytes(4).toString("hex")}`;
  writeFileSync(tmpPath, JSON.stringify(data));
  renameSync(tmpPath, path);
}

/** Drops the globally-oldest entry (by `created_at`) across every commit
 * in `data`, repeating until the serialized size is back under the cap.
 * Mutates and returns `data`. */
function trimToByteCap(data, maxBytes) {
  for (;;) {
    const size = Buffer.byteLength(JSON.stringify(data));
    if (size <= maxBytes) return data;
    let oldestSha = null;
    let oldestIdx = -1;
    let oldestAt = Infinity;
    for (const [sha, entries] of Object.entries(data.commits)) {
      for (let i = 0; i < entries.length; i++) {
        const at = Date.parse(entries[i].created_at) || 0;
        if (at < oldestAt) {
          oldestAt = at;
          oldestSha = sha;
          oldestIdx = i;
        }
      }
    }
    if (oldestSha === null) return data; // nothing left to trim, give up
    data.commits[oldestSha].splice(oldestIdx, 1);
    if (data.commits[oldestSha].length === 0) delete data.commits[oldestSha];
  }
}

/** Appends one evidence entry for `owner/repo`'s `sha`, trims per-commit
 * and per-repo-file bounds, and persists atomically. Returns the stored
 * entry. */
export async function appendEvidence({ owner, repo, sha, entry }) {
  const path = repoFilePath(owner, repo);
  return withLock(`${path}.lock`, () => {
    const data = readRepoFile(path);
    if (!data.commits[sha]) data.commits[sha] = [];
    data.commits[sha].push(entry);
    if (data.commits[sha].length > MAX_PER_COMMIT) {
      data.commits[sha] = data.commits[sha].slice(data.commits[sha].length - MAX_PER_COMMIT);
    }
    trimToByteCap(data, MAX_REPO_FILE_BYTES);
    writeRepoFileAtomic(path, data);
    return entry;
  });
}

/** Read-only -- no lock needed (a concurrent write landing mid-read is a
 * normal, harmless race for a display-only GET; worst case is seeing one
 * fewer/extra entry than a request a few ms later would). */
export function listEvidenceForCommit({ owner, repo, sha }) {
  const data = readRepoFile(repoFilePath(owner, repo));
  return data.commits[sha] ?? [];
}

export function listEvidenceForShas({ owner, repo, shas }) {
  const data = readRepoFile(repoFilePath(owner, repo));
  const out = [];
  for (const sha of shas) for (const entry of data.commits[sha] ?? []) out.push(entry);
  out.sort((a, b) => Date.parse(b.created_at) - Date.parse(a.created_at));
  return out;
}
