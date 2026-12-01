// RIT-ACT gap 2 (2026-12-01, "no pasted tokens"): wraps the SAME real
// engine OAuth2 "Rit CLI" application apps/rithub-device-auth already uses
// for `rit login` (client_id confirmed live, id 5) -- not a new app, this
// pass only added a third redirect_uri,
// https://rithub.dev/approvals/oauth/callback, alongside its existing
// loopback one and the device-flow one. Non-confidential client (no
// secret) -- PKCE carries the proof of possession instead, same pattern as
// apps/rithub-device-auth/src/ritOAuth.mjs (copied, this codebase's
// existing no-shared-package-yet convention).
const RITHUB_BASE_URL = (process.env.RITHUB_BASE_URL || "https://rithub.dev").replace(/\/+$/, "");
const CLIENT_ID = process.env.RITHUB_APPROVALS_OAUTH_CLIENT_ID || "";
const REDIRECT_URI = `${RITHUB_BASE_URL}/approvals/oauth/callback`;

// Real bug found live, 2026-12-01 ("enforced, not opt-in" pass): this used
// to be a NARROWER scope list than apps/rithub-device-auth's GRANTED_SCOPE
// -- both wrap the SAME engine OAuth2 app ("Rit CLI"), and the engine stores
// (at most) one grant per app per user. A human who ran `rit login`
// first (now the common case -- every device sign-in defaults to agent)
// and then clicked "Authorize" here got a real, reproducible
// `server_error: a grant exists with different scope` -- confirmed live
// against rithub.dev with a fresh test account, in this exact order, while
// building the "New agent token" button below (which goes through this
// same file). Fix: this app has exactly ONE real scope list across every
// purpose that uses it -- device sign-in, this "act as me" authorize, and
// the new "New agent token" button -- so every authorize against it is
// the same grant, never a conflicting one. If `rit`'s own CLI scope needs
// (packages/rithub-cli/src/push-approval.mjs etc.) ever drift from what
// landing/denying a push needs, that is still fine: a wider shared scope
// never has to equal "only what this one caller uses".
export const GRANTED_SCOPE = [
  "read:repository",
  "write:repository",
  "read:issue",
  "write:issue",
  "read:organization",
  "write:organization",
  "read:user",
  "write:user",
  "read:package",
  "write:package",
].join(" ");

export function isConfigured() {
  return Boolean(CLIENT_ID);
}

export function buildAuthorizeUrl({ state, codeChallenge }) {
  const url = new URL(`${RITHUB_BASE_URL}/login/oauth/authorize`);
  url.searchParams.set("client_id", CLIENT_ID);
  url.searchParams.set("redirect_uri", REDIRECT_URI);
  url.searchParams.set("response_type", "code");
  url.searchParams.set("scope", GRANTED_SCOPE);
  url.searchParams.set("state", state);
  url.searchParams.set("code_challenge", codeChallenge);
  url.searchParams.set("code_challenge_method", "S256");
  return url.toString();
}

/** Exchanges the authorization code for a real access token, authenticated
 * via the PKCE verifier (no client_secret -- this is a public client). */
export async function exchangeCode({ code, codeVerifier }) {
  const res = await fetch(`${RITHUB_BASE_URL}/login/oauth/access_token`, {
    method: "POST",
    headers: { "content-type": "application/json", accept: "application/json" },
    body: JSON.stringify({
      client_id: CLIENT_ID,
      grant_type: "authorization_code",
      code,
      redirect_uri: REDIRECT_URI,
      code_verifier: codeVerifier,
    }),
    signal: AbortSignal.timeout(10_000),
  });
  const text = await res.text();
  let body = null;
  try {
    body = text ? JSON.parse(text) : null;
  } catch {
    body = null;
  }
  if (!res.ok || !body?.access_token) {
    throw new Error(body?.error_description || body?.message || `token exchange failed (HTTP ${res.status})`);
  }
  return { accessToken: body.access_token, scope: GRANTED_SCOPE };
}
