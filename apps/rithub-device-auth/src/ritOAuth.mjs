// Wraps the engine's own real OAuth2 "Rit CLI" application (client_id
// confirmed live 2026-12-01 via `GET /user/applications/oauth2`,
// registered 2026-11-18 -- not a new app, this pass only added a second
// redirect_uri for /api/rit/device/callback alongside its existing
// loopback one). Non-confidential client (no secret) -- PKCE carries the
// proof of possession instead, confirmed live: the authorize + token
// exchange below was exercised end-to-end against rithub.dev's real
// engine with a real browser session before this file was written, and
// the server accepted a space-separated `scope` string (not comma --
// the engine's PAT-generation CLI flag uses commas, its OAuth2 `scope` query
// param uses the standard OAuth2 space-delimited form; confirmed from the
// live consent screen's own rendered scope list).
const RITHUB_BASE_URL = (process.env.RITHUB_BASE_URL || "https://rithub.dev").replace(/\/+$/, "");
const CLIENT_ID = process.env.RITHUB_DEVICE_OAUTH_CLIENT_ID || "";
const REDIRECT_URI = `${RITHUB_BASE_URL}/api/rit/device/callback`;

// What `rit` actually needs: repository + issue + organization + user +
// package, read and write (matches the task spec's scope list).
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

/** Builds the real engine authorize URL the browser is redirected to once
 * a signed-in human approves a pending device code. `state` is the
 * device_code's own hash -- it never leaves the server except inside
 * this one redirect, and knowing it doesn't let anyone derive the real
 * device_code (one-way hash), so reusing it as the OAuth `state` avoids a
 * second correlation table. */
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
