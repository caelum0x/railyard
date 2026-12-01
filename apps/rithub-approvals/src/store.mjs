// File-backed approvals ledger. Same atomic O_CREAT|O_EXCL lock-file
// pattern already proven in this monorepo (ai-knowledges/agent-harness's
// repo-claim-ledger.mjs, apps/rithub-mcp's agentTokens.mjs) -- a flat JSON
// file is enough here: pending approvals are a handful at a time, never a
// high-write-volume table, and this keeps the service dependency-free
// (no Postgres client) for its first real pass. Nothing here is secret
// (no tokens are ever stored -- every git/API call that needs a credential
// takes it as a per-request argument and never persists it), so this file
// does not need the encrypt-at-rest treatment agent-tokens.json gets.
import {
  existsSync,
  mkdirSync,
  readFileSync,
  writeFileSync,
  renameSync,
  openSync,
  closeSync,
  unlinkSync,
  statSync,
  chmodSync,
} from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { randomBytes } from "node:crypto";

const DATA_DIR = process.env.RITHUB_APPROVALS_DATA_DIR || join(dirname(dirname(fileURLToPath(import.meta.url))), "data");
const STORE_PATH = join(DATA_DIR, "approvals.json");
const LOCK_PATH = join(DATA_DIR, "approvals.lock");
const LOCK_STALE_MS = 10_000;
const LOCK_WAIT_MS = 5_000;

function sleep(ms) {
  return new Promise((r) => setTimeout(r, ms));
}

async function withLock(fn) {
  mkdirSync(DATA_DIR, { recursive: true });
  const deadline = Date.now() + LOCK_WAIT_MS;
  for (;;) {
    try {
      const fd = openSync(LOCK_PATH, "wx");
      writeFileSync(fd, String(process.pid));
      closeSync(fd);
      break;
    } catch (err) {
      if (err.code !== "EEXIST") throw err;
      try {
        if (Date.now() - statSync(LOCK_PATH).mtimeMs > LOCK_STALE_MS) {
          unlinkSync(LOCK_PATH);
          continue;
        }
      } catch {
        continue;
      }
      if (Date.now() > deadline) throw new Error("approvals.lock: LOCK_TIMEOUT");
      await sleep(10 + Math.random() * 25);
    }
  }
  try {
    return await fn();
  } finally {
    try {
      unlinkSync(LOCK_PATH);
    } catch {
      /* already gone -- fine */
    }
  }
}

function readStore() {
  if (!existsSync(STORE_PATH)) return { version: 1, approvals: {} };
  try {
    const raw = JSON.parse(readFileSync(STORE_PATH, "utf8"));
    if (!raw || typeof raw !== "object" || typeof raw.approvals !== "object") return { version: 1, approvals: {} };
    return raw;
  } catch {
    // A corrupt ledger must never block every future approval -- start
    // clean rather than throwing (same stance as agent-tokens.mjs).
    return { version: 1, approvals: {} };
  }
}

function writeStore(store) {
  mkdirSync(DATA_DIR, { recursive: true });
  const tmp = `${STORE_PATH}.tmp.${process.pid}.${Date.now()}`;
  writeFileSync(tmp, JSON.stringify(store, null, 2) + "\n");
  renameSync(tmp, STORE_PATH);
  try {
    chmodSync(STORE_PATH, 0o600);
  } catch {
    /* best effort */
  }
}

export function newId() {
  return randomBytes(9).toString("base64url"); // short enough for a CLI arg, long enough to not collide
}

export async function createApproval(record) {
  return withLock(() => {
    const store = readStore();
    store.approvals[record.id] = record;
    writeStore(store);
    return record;
  });
}

export async function getApproval(id) {
  return withLock(() => readStore().approvals[id] ?? null);
}

export async function updateApproval(id, patch) {
  return withLock(() => {
    const store = readStore();
    const existing = store.approvals[id];
    if (!existing) return null;
    const next = { ...existing, ...patch };
    store.approvals[id] = next;
    writeStore(store);
    return next;
  });
}

export async function deleteApproval(id) {
  return withLock(() => {
    const store = readStore();
    if (!store.approvals[id]) return false;
    delete store.approvals[id];
    writeStore(store);
    return true;
  });
}

export async function listApprovals({ owner, repo, status } = {}) {
  return withLock(() => {
    const store = readStore();
    return Object.values(store.approvals)
      .filter((a) => (!owner || a.owner === owner) && (!repo || a.repo === repo) && (!status || a.status === status))
      .sort((a, b) => new Date(b.createdAt) - new Date(a.createdAt));
  });
}
