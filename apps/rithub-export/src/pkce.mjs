// PKCE (RFC 7636) helpers. Copied from apps/rithub-device-auth/src/pkce.mjs
// (this codebase's existing no-shared-package-yet convention for small pm2
// services on this box) -- same engine OAuth2 "Rit CLI" application
// (client_id confirmed live 2026-12-01, now carrying a third redirect_uri,
// https://rithub.dev/approvals/oauth/callback, for this service) is a
// non-confidential client -- no client_secret -- so the authorization-code
// exchange below is authenticated with a PKCE code_verifier instead.
import crypto from "node:crypto";

export function newVerifier() {
  return crypto.randomBytes(32).toString("base64url");
}

export function challengeFor(verifier) {
  return crypto.createHash("sha256").update(verifier).digest("base64url");
}
