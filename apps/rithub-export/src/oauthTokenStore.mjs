// RIT-RET (2026-12-01): "no pasted tokens" for export too -- same real
// one-time OAuth2 (PKCE) consent + encrypted-at-rest token store pattern
// as apps/rithub-approvals's oauthTokenStore.mjs (copied, this codebase's
// existing no-shared-package-yet convention for small pm2 services on
// this box), own data dir/encryption key -- export never shares a
// credential with any other service. AES-256-GCM, keyed by login.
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
import { randomBytes, createCipheriv, createDecipheriv } from "node:crypto";

const DATA_DIR = process.env.RITHUB_EXPORT_DATA_DIR || join(dirname(dirname(fileURLToPath(import.meta.url))), "data");
const STORE_PATH = join(DATA_DIR, "user-oauth-tokens.json");
const LOCK_PATH = join(DATA_DIR, "user-oauth-tokens.lock");
const KEY_PATH = join(DATA_DIR, "oauth-token-key.hex");
const LOCK_STALE_MS = 10_000;
const LOCK_WAIT_MS = 5_000;

function sleep(ms) {
  return new Promise((r) => setTimeout(r, ms));
}

function loadKey() {
  const envKey = process.env.RITHUB_EXPORT_TOKEN_KEY;
  if (envKey) {
    const buf = Buffer.from(envKey, "hex");
    if (buf.length !== 32) throw new Error("RITHUB_EXPORT_TOKEN_KEY must be 32 bytes hex (64 hex chars).");
    return buf;
  }
  mkdirSync(DATA_DIR, { recursive: true });
  if (existsSync(KEY_PATH)) return Buffer.from(readFileSync(KEY_PATH, "utf8").trim(), "hex");
  const generated = randomBytes(32);
  writeFileSync(KEY_PATH, generated.toString("hex"));
  try {
    chmodSync(KEY_PATH, 0o600);
  } catch {
    /* best effort */
  }
  return generated;
}

let cachedKey = null;
function encryptionKey() {
  if (!cachedKey) cachedKey = loadKey();
  return cachedKey;
}

function encrypt(plaintext) {
  const iv = randomBytes(12);
  const cipher = createCipheriv("aes-256-gcm", encryptionKey(), iv);
  const data = Buffer.concat([cipher.update(plaintext, "utf8"), cipher.final()]);
  const tag = cipher.getAuthTag();
  return { iv: iv.toString("hex"), tag: tag.toString("hex"), data: data.toString("hex") };
}

function decrypt(enc) {
  const decipher = createDecipheriv("aes-256-gcm", encryptionKey(), Buffer.from(enc.iv, "hex"));
  decipher.setAuthTag(Buffer.from(enc.tag, "hex"));
  const out = Buffer.concat([decipher.update(Buffer.from(enc.data, "hex")), decipher.final()]);
  return out.toString("utf8");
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
      if (Date.now() > deadline) throw new Error("user-oauth-tokens.lock: LOCK_TIMEOUT");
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
  if (!existsSync(STORE_PATH)) return { version: 1, byLogin: {} };
  try {
    const raw = JSON.parse(readFileSync(STORE_PATH, "utf8"));
    if (!raw || typeof raw !== "object" || typeof raw.byLogin !== "object") return { version: 1, byLogin: {} };
    return raw;
  } catch {
    return { version: 1, byLogin: {} };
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

export async function saveTokenForLogin(login, { accessToken, scope }) {
  return withLock(() => {
    const store = readStore();
    store.byLogin[login] = { encToken: encrypt(accessToken), scope: scope || null, authorizedAt: new Date().toISOString() };
    writeStore(store);
    return true;
  });
}

export function tokenForLogin(login) {
  const store = readStore();
  const record = store.byLogin[login];
  if (!record) return null;
  try {
    return decrypt(record.encToken);
  } catch {
    return null;
  }
}

export async function clearTokenForLogin(login) {
  return withLock(() => {
    const store = readStore();
    if (!store.byLogin[login]) return false;
    delete store.byLogin[login];
    writeStore(store);
    return true;
  });
}

/** Every login with a stored, usable token -- the nightly job's opt-in
 * sweep only ever walks this list, never an arbitrary account. */
export function allLoginsWithToken() {
  return Object.keys(readStore().byLogin);
}
