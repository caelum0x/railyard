// Dynamic Client Registration (RFC 7591) store: every MCP client that
// POSTs /mcp-oauth/register gets its own client_id persisted here, so a
// Claude Code / Cursor / VS Code / etc. install only ever registers once
// (re-registering on every connect would be a worse version of the
// paste-a-token friction this whole feature exists to remove). File-based
// JSON, same atomic-write-plus-lock pattern as apps/rithub-approvals'
// src/agentSessionTokens.mjs -- this data is small (one record per
// distinct MCP client *install*, not per end user) and this service has
// no database of its own.
import { existsSync, mkdirSync, readFileSync, writeFileSync, renameSync, chmodSync, unlinkSync, openSync, closeSync, constants as fsConstants } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import crypto from "node:crypto";

const DATA_DIR = process.env.RITHUB_MCP_OAUTH_DATA_DIR || join(dirname(dirname(fileURLToPath(import.meta.url))), "data");
const STORE_PATH = join(DATA_DIR, "dcr-clients.json");
const LOCK_PATH = join(DATA_DIR, "dcr-clients.lock");

async function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

async function withLock(fn) {
  mkdirSync(DATA_DIR, { recursive: true });
  const deadline = Date.now() + 5000;
  for (;;) {
    try {
      closeSync(openSync(LOCK_PATH, fsConstants.O_CREAT | fsConstants.O_EXCL | fsConstants.O_WRONLY));
      break;
    } catch {
      if (Date.now() > deadline) throw new Error("dcr-clients.lock: LOCK_TIMEOUT");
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
  if (!existsSync(STORE_PATH)) return { version: 1, clients: {} };
  try {
    const raw = JSON.parse(readFileSync(STORE_PATH, "utf8"));
    if (!raw || typeof raw !== "object" || typeof raw.clients !== "object") return { version: 1, clients: {} };
    return raw;
  } catch {
    return { version: 1, clients: {} };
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

/** Registers a new public (no-secret) OAuth client. `redirectUris` must be
 * a non-empty array of absolute URIs -- the one real check this service
 * can make without knowing anything about the caller; OAuth 2.1 leaves
 * tighter validation (loopback-only for native apps, etc.) to the
 * authorization step, where the actual redirect_uri used is compared
 * against this exact list. */
export async function registerClient({ redirectUris, clientName, grantTypes, responseTypes }) {
  if (!Array.isArray(redirectUris) || redirectUris.length === 0) {
    throw new Error("redirect_uris must be a non-empty array");
  }
  for (const uri of redirectUris) {
    try {
      new URL(uri);
    } catch {
      throw new Error(`redirect_uris contains an invalid URI: ${uri}`);
    }
  }
  const clientId = `mcpc_${crypto.randomBytes(16).toString("base64url")}`;
  const record = {
    client_id: clientId,
    client_name: typeof clientName === "string" && clientName.trim() ? clientName.trim().slice(0, 200) : "MCP client",
    redirect_uris: redirectUris,
    grant_types: Array.isArray(grantTypes) && grantTypes.length ? grantTypes : ["authorization_code", "refresh_token"],
    response_types: Array.isArray(responseTypes) && responseTypes.length ? responseTypes : ["code"],
    token_endpoint_auth_method: "none", // public client -- PKCE carries proof of possession
    created_at: new Date().toISOString(),
  };
  await withLock(async () => {
    const store = readStore();
    store.clients[clientId] = record;
    writeStore(store);
  });
  return record;
}

export async function getClient(clientId) {
  const store = readStore();
  return store.clients[clientId] || null;
}
