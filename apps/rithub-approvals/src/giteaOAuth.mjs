// RIT-ACT gap 2 (2026-12-01, "no pasted tokens"): wraps the SAME real
// engine OAuth2 "Rit CLI" application apps/rithub-device-auth already uses
// for `rit login` (client_id confirmed live, id 5) -- not a new app, this
// pass only added a third redirect_uri,
// https://rithub.dev/approvals/oauth/callback, alongside its existing
// loopback one and the device-flow one. Non-confidential client (no
// secret) -- PKCE carries the proof of possession instead, same pattern as
// apps/rithub-device-auth/src/giteaOAuth.mjs (copied, this codebase's
// existing no-shared-package-yet convention).
const RITHUB_BASE_URL = (process.env.RITHUB_BASE_URL || "https://rithub.dev").replace(/\/+$/, "");
const CLIENT_ID = process.env.RITHUB_APPROVALS_OAUTH_CLIENT_ID || "";
const REDIRECT_URI = `${RITHUB_BASE_URL}/approvals/oauth/callback`;

// What landing/denying a held push actually needs: read the repo's push
// permission (read:repository), and perform the real landing push/branch
// delete with this human's own token (write:repository) -- same scope
// shape as rithub-device-auth's GRANTED_SCOPE, read:user for "who is this".
export const GRANTED_SCOPE = ["read:repository", "write:repository", "read:user"].join(" ");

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
