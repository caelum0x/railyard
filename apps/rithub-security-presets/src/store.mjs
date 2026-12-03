// RIT-BRD: tiny JSON-file store of "which preset applied to which repo,
// with what findings" -- same shape (atomic tmp-then-rename write, short
// stale-lock-cleared lock file) as
// apps/rithub-agent-gateway/src/pushCapLedger.mjs, since this is the same
// class of problem (many short-lived writes, one small store, no real
// concurrency expected but correctness shouldn't depend on that).
import { existsSync, mkdirSync, readFileSync, writeFileSync, renameSync, openSync, closeSync, unlinkSync, statSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const DATA_DIR = process.env.RITHUB_SECURITY_PRESETS_DATA_DIR || join(dirname(dirname(fileURLToPath(import.meta.url))), "data");
const STORE_PATH = join(DATA_DIR, "applied-presets.json");
const LOCK_PATH = join(DATA_DIR, "applied-presets.lock");
const LOCK_STALE_MS = 5_000;
const LOCK_WAIT_MS = 2_000;

function withLockSync(fn) {
  mkdirSync(DATA_DIR, { recursive: true });
  const deadline = Date.now() + LOCK_WAIT_MS;
  for (;;) {
    try {
      const fd = openSync(LOCK_PATH, "wx");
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
      if (Date.now() > deadline) throw new Error("applied-presets.lock: LOCK_TIMEOUT");
      const until = Date.now() + 5 + Math.random() * 15;
      while (Date.now() < until) {}
    }
  }
  try {
    return fn();
  } finally {
    try {
      unlinkSync(LOCK_PATH);
    } catch {}
  }
}

function readStore() {
  if (!existsSync(STORE_PATH)) return {};
  try {
    const raw = JSON.parse(readFileSync(STORE_PATH, "utf8"));
    return raw && typeof raw === "object" ? raw : {};
  } catch {
    return {};
  }
}

function writeStore(store) {
  mkdirSync(DATA_DIR, { recursive: true });
  const tmp = `${STORE_PATH}.tmp.${process.pid}.${Date.now()}`;
  writeFileSync(tmp, JSON.stringify(store));
  renameSync(tmp, STORE_PATH);
}

function keyFor(owner, repo) {
  return `${owner.toLowerCase()}/${repo.toLowerCase()}`;
}

export function getApplied(owner, repo) {
  return withLockSync(() => readStore()[keyFor(owner, repo)] || null);
}

export function setApplied(owner, repo, record) {
  withLockSync(() => {
    const store = readStore();
    store[keyFor(owner, repo)] = { ...record, appliedAt: new Date().toISOString() };
    writeStore(store);
  });
}

export function hasApplied(owner, repo) {
  return Boolean(getApplied(owner, repo));
}
