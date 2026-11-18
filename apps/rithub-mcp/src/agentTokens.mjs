// Agent-scoped tokens: narrower-than-PAT, repo-bound, scope-limited
// credentials any repo owner can mint for an agent to use against exactly
// one repo. Backed by the owner's own real Rithub token (encrypted at
// rest); this service never needs its own account or admin credential --
// minting just wraps the caller's existing token in a repo+scope fence.
//
// Storage: data/agent-tokens.json (gitignored, 0600), guarded by the same
// atomic O_CREAT|O_EXCL lock-file mutex pattern as
// ai-knowledges/agent-harness/scripts/repo-claim-ledger.mjs (proven,
// dependency-free, safe across the HTTP server process and the separate
// agent-worker poller process on the same box).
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
import { randomBytes, createHash, createCipheriv, createDecipheriv } from "node:crypto";

const DATA_DIR = process.env.RITHUB_MCP_DATA_DIR || join(dirname(dirname(fileURLToPath(import.meta.url))), "data");
const STORE_PATH = join(DATA_DIR, "agent-tokens.json");
const LOCK_PATH = join(DATA_DIR, "agent-tokens.lock");
const KEY_PATH = join(DATA_DIR, "token-key.hex");
const LOCK_STALE_MS = 10_000;
const LOCK_WAIT_MS = 5_000;

export const SCOPES = ["read", "pr", "full"];
export const TOKEN_PREFIX = "rtat_";

function sleep(ms) {
  return new Promise((r) => setTimeout(r, ms));
}

function loadKey() {
  const envKey = process.env.RITHUB_MCP_TOKEN_KEY;
  if (envKey) {
    const buf = Buffer.from(envKey, "hex");
    if (buf.length !== 32) throw new Error("RITHUB_MCP_TOKEN_KEY must be 32 bytes hex (64 hex chars).");
    return buf;
  }
  mkdirSync(DATA_DIR, { recursive: true });
  if (existsSync(KEY_PATH)) return Buffer.from(readFileSync(KEY_PATH, "utf8").trim(), "hex");
  const generated = randomBytes(32);
  writeFileSync(KEY_PATH, generated.toString("hex"));
  try {
    chmodSync(KEY_PATH, 0o600);
  } catch {
    /* best effort on filesystems without POSIX permissions */
  }
  return generated;
}

let cachedKey = null;
function encryptionKey() {
  if (!cachedKey) cachedKey = loadKey();
  return cachedKey;
}

export function encrypt(plaintext) {
  const iv = randomBytes(12);
  const cipher = createCipheriv("aes-256-gcm", encryptionKey(), iv);
  const data = Buffer.concat([cipher.update(plaintext, "utf8"), cipher.final()]);
  const tag = cipher.getAuthTag();
  return { iv: iv.toString("hex"), tag: tag.toString("hex"), data: data.toString("hex") };
}

export function decrypt(enc) {
  const decipher = createDecipheriv("aes-256-gcm", encryptionKey(), Buffer.from(enc.iv, "hex"));
  decipher.setAuthTag(Buffer.from(enc.tag, "hex"));
  const out = Buffer.concat([decipher.update(Buffer.from(enc.data, "hex")), decipher.final()]);
  return out.toString("utf8");
}

export function generateToken() {
  return TOKEN_PREFIX + randomBytes(32).toString("base64url");
}

export function hashToken(token) {
  return createHash("sha256").update(token, "utf8").digest("hex");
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
      if (Date.now() > deadline) throw new Error("agent-tokens.lock: LOCK_TIMEOUT");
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
  if (!existsSync(STORE_PATH)) return { version: 1, tokens: {} };
  try {
    const raw = JSON.parse(readFileSync(STORE_PATH, "utf8"));
    if (!raw || typeof raw !== "object" || typeof raw.tokens !== "object") return { version: 1, tokens: {} };
    return raw;
  } catch {
    // A corrupt ledger must never block every future mint -- start clean
    // rather than throwing (same stance as repo-claim-ledger.mjs).
    return { version: 1, tokens: {} };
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

function isExpired(record, at = Date.now()) {
  return new Date(record.expiresAt).getTime() <= at;
}

/** Mints a new agent-scoped token and persists it. Returns the raw token ONCE -- it is never retrievable again, only its metadata. */
export async function mintToken({ repoOwner, repoName, scope, ttlHours, label, backingToken, mintedByLogin, purpose = "manual" }) {
  if (!SCOPES.includes(scope)) throw new Error(`scope must be one of ${SCOPES.join(", ")}.`);
  if (!backingToken) throw new Error("backingToken is required.");
  const token = generateToken();
  const id = hashToken(token);
  const record = {
    id,
    repoOwner,
    repoName,
    scope,
    label: label || null,
    purpose,
    mintedByLogin,
    encBackingToken: encrypt(backingToken),
    createdAt: new Date().toISOString(),
    expiresAt: new Date(Date.now() + ttlHours * 3600_000).toISOString(),
    revoked: false,
    lastUsedAt: null,
  };
  await withLock(() => {
    const store = readStore();
    store.tokens[id] = record;
    writeStore(store);
  });
  return { token, id, expiresAt: record.expiresAt };
}

/** Looks up a presented token; returns its binding + decrypted backing token, or null if unknown/revoked/expired. Updates lastUsedAt. */
export async function lookupToken(token) {
  const id = hashToken(token);
  return withLock(() => {
    const store = readStore();
    const record = store.tokens[id];
    if (!record || record.revoked || isExpired(record)) return null;
    record.lastUsedAt = new Date().toISOString();
    store.tokens[id] = record;
    writeStore(store);
    return { ...record, backingToken: decrypt(record.encBackingToken) };
  });
}

/** Lists active tokens for one repo, metadata only (never the raw token or its encrypted blob). */
export async function listTokensForRepo(repoOwner, repoName, { purpose } = {}) {
  return withLock(() => {
    const store = readStore();
    const now = Date.now();
    return Object.values(store.tokens)
      .filter((t) => t.repoOwner === repoOwner && t.repoName === repoName && !t.revoked && !isExpired(t, now) && (!purpose || t.purpose === purpose))
      .map(({ encBackingToken, ...safe }) => safe)
      .sort((a, b) => new Date(b.createdAt) - new Date(a.createdAt));
  });
}

/** Internal use only (agentWorker.mjs): every active token for a purpose, including the encrypted backing credential. Never exposed over MCP/REST. */
export async function listAllActive({ purpose } = {}) {
  return withLock(() => {
    const store = readStore();
    const now = Date.now();
    return Object.values(store.tokens).filter((t) => !t.revoked && !isExpired(t, now) && (!purpose || t.purpose === purpose));
  });
}

export async function revokeToken(id, { requireMintedByLogin } = {}) {
  return withLock(() => {
    const store = readStore();
    const record = store.tokens[id];
    if (!record) return { revoked: false, reason: "not_found" };
    if (requireMintedByLogin && record.mintedByLogin !== requireMintedByLogin) return { revoked: false, reason: "not_owner" };
    record.revoked = true;
    store.tokens[id] = record;
    writeStore(store);
    return { revoked: true };
  });
}

export async function revokeAllForRepo(repoOwner, repoName, { purpose } = {}) {
  return withLock(() => {
    const store = readStore();
    let count = 0;
    for (const record of Object.values(store.tokens)) {
      if (record.repoOwner === repoOwner && record.repoName === repoName && !record.revoked && (!purpose || record.purpose === purpose)) {
        record.revoked = true;
        count++;
      }
    }
    if (count) writeStore(store);
    return { revokedCount: count };
  });
}
