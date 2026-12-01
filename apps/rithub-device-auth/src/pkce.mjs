// PKCE (RFC 7636) helpers. The engine's own "Rit CLI" OAuth2 application
// (client_id confirmed live 2026-12-01, registered 2026-11-18, extended
// this pass with a second redirect_uri for /api/rit/device/callback) is a
// non-confidential client -- no client_secret -- so the authorization-code
// exchange is authenticated with a PKCE code_verifier instead. This
// service holds the verifier server-side (never sent to the browser or
// the CLI) and only ever hands the CLI the final access token.
import crypto from "node:crypto";

export function newVerifier() {
  return crypto.randomBytes(32).toString("base64url");
}

export function challengeFor(verifier) {
  return crypto.createHash("sha256").update(verifier).digest("base64url");
}
