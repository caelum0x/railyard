// PKCE (RFC 7636) helpers -- byte-for-byte the same shape as
// apps/rithub-device-auth/src/pkce.mjs (kept as its own small copy rather
// than a shared package: this service has no build step / workspace link
// to that app, and the two functions are three lines each).
import crypto from "node:crypto";

export function newVerifier() {
  return crypto.randomBytes(32).toString("base64url");
}

export function challengeFor(verifier) {
  return crypto.createHash("sha256").update(verifier).digest("base64url");
}
