// In-memory device-flow store. A device code is short-lived (10 minutes)
// and single-use, so there is no need for a database here -- a restart
// simply fails any in-flight sign-in, which is the same user experience
// as the code expiring, and the CLI already handles "expired, run `rit
// login` again" cleanly.
//
// Only a SHA-256 hash of the device_code is ever stored (per the owner's
// spec: "store only a hash of device codes, single use"). The raw
// device_code is handed to the CLI once, in the /api/rit/device/code
// response, and never written anywhere after that.
import crypto from "node:crypto";
import { newUserCode } from "./userCode.mjs";

const EXPIRES_IN_SECONDS = 600;
const POLL_INTERVAL_SECONDS = 5;
const MIN_POLL_GAP_MS = (POLL_INTERVAL_SECONDS - 1) * 1000; // one second of slack before "slow_down"

const byHash = new Map(); // deviceCodeHash -> record
const byUserCode = new Map(); // normalized user_code -> deviceCodeHash

export function hashDeviceCode(deviceCode) {
  return crypto.createHash("sha256").update(deviceCode).digest("hex");
}

function sweepExpired() {
  const now = Date.now();
  for (const [hash, record] of byHash) {
    if (record.expiresAt < now) {
      byHash.delete(hash);
      byUserCode.delete(record.userCode);
    }
  }
}

/** Creates a new pending device-flow record. Returns the raw device_code
 * (given to the CLI) and the record (kept server-side, keyed by its hash).
 * `requestedKind`: `"agent"` when the CLI asked explicitly (`rit login
 * --agent`) -- see bin/start.mjs's `handleDeviceCode` and the /device
 * page's own header comment for why this locks the page's checkbox
 * instead of just pre-checking it. */
export function createDevice({ requestedKind } = {}) {
  sweepExpired();
  const deviceCode = crypto.randomBytes(32).toString("base64url");
  const hash = hashDeviceCode(deviceCode);
  const userCode = (function pick() {
    // Re-roll on the astronomically unlikely active collision rather than
    // ever handing out a code that resolves to someone else's sign-in.
    for (let attempt = 0; attempt < 5; attempt++) {
      const candidate = newUserCode();
      if (!byUserCode.has(candidate)) return candidate;
    }
    throw new Error("could not allocate a unique user_code");
  })();
  const now = Date.now();
  const record = {
    deviceCodeHash: hash,
    userCode,
    status: "pending", // pending -> authorizing -> approved | denied
    createdAt: now,
    expiresAt: now + EXPIRES_IN_SECONDS * 1000,
    lastPollAt: 0,
    codeVerifier: null,
    accessToken: null,
    scope: null,
    consumed: false,
    requestedKind: requestedKind === "agent" ? "agent" : null,
    // RIT-ACT "enforced, not opt-in" (2026-12-01): every device-flow
    // token defaults to "agent" -- a human has to actively opt OUT on the
    // /device page (tick "this is me") to get the old, unmarked,
    // behaves-exactly-like-before personal token. Decided for real in
    // `setKind` once the human has actually seen (or been denied, if
    // `requestedKind` is already "agent") that choice.
    kind: "agent",
  };
  byHash.set(hash, record);
  byUserCode.set(userCode, hash);
  return { deviceCode, record, expiresIn: EXPIRES_IN_SECONDS, interval: POLL_INTERVAL_SECONDS };
}

/** Called from /device/authorize once the human has (or, if
 * `requestedKind` is "agent", could not have) made the personal/agent
 * choice. A no-op setter kept in `store.mjs` rather than mutated inline,
 * matching this file's existing `markApproved`/`markDenied` convention. */
export function setKind(record, kind) {
  record.kind = kind === "human" ? "human" : "agent";
}

export function getByUserCode(userCode) {
  sweepExpired();
  const hash = byUserCode.get(userCode);
  return hash ? byHash.get(hash) : null;
}

export function getByHash(hash) {
  sweepExpired();
  return byHash.get(hash) ?? null;
}

/** Called once the browser lands on /device/authorize with a valid
 * session + matching pending record: stores the PKCE verifier this
 * attempt will use and marks the record "authorizing" so a second
 * /device page load for the same code doesn't start a second PKCE pair. */
export function markAuthorizing(record, codeVerifier) {
  record.status = "authorizing";
  record.codeVerifier = codeVerifier;
}

export function markApproved(record, accessToken, scope) {
  record.status = "approved";
  record.accessToken = accessToken;
  record.scope = scope;
}

export function markDenied(record) {
  record.status = "denied";
}

/** Polling rate-limit: returns true if this poll should be told
 * "slow_down" instead of being answered normally. */
export function tooSoon(record) {
  const now = Date.now();
  if (record.lastPollAt && now - record.lastPollAt < MIN_POLL_GAP_MS) return true;
  record.lastPollAt = now;
  return false;
}

/** Single-use: once an approved token has been handed to the CLI, the
 * record is removed so a stolen/replayed device_code can never poll its
 * way to the same token twice. */
export function consumeAndDelete(record) {
  record.consumed = true;
  byHash.delete(record.deviceCodeHash);
  byUserCode.delete(record.userCode);
}

export function deleteRecord(record) {
  byHash.delete(record.deviceCodeHash);
  byUserCode.delete(record.userCode);
}
