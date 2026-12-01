// Wraps the engine's own real OAuth2 "Rit CLI" application -- the SAME
// shared app apps/rithub-device-auth, apps/rithub-approvals and
// apps/rithub-export already use (client_id a7e89e94-f193-4c2a-b24c-
// 3f5322e639b0, registered 2026-11-18, non-confidential/public client,
// PKCE instead of a client_secret). This service added a 4th redirect_uri
// to that one app (https://rithub.dev/mcp-oauth/authorize/callback,
// 2026-12-01) rather than registering a new one -- same "one real OAuth2
// app, one redirect_uri per service" pattern already established.
const RITHUB_BASE_URL = (process.env.RITHUB_BASE_URL || "https://rithub.dev").replace(/\/+$/, "");
const CLIENT_ID = process.env.RITHUB_MCP_OAUTH_CLIENT_ID || "";
export const REDIRECT_URI = `${RITHUB_BASE_URL}/mcp-oauth/authorize/callback`;

// Same scope list as rithub-device-auth's GRANTED_SCOPE -- this is what
// `/mcp`'s tools actually exercise (repos, issues, orgs, user, packages).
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

/** Builds the real engine authorize URL for OUR OWN (service-side) PKCE
 * pair -- decoupled from the MCP client's own code_challenge, which this
 * service verifies separately at /mcp-oauth/token. `state` here is this
 * service's own relay-state id, round-tripped back to /authorize/callback. */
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

async function tokenRequest(body) {
  const res = await fetch(`${RITHUB_BASE_URL}/login/oauth/access_token`, {
    method: "POST",
    headers: { "content-type": "application/json", accept: "application/json" },
    body: JSON.stringify({ client_id: CLIENT_ID, ...body }),
    signal: AbortSignal.timeout(10_000),
  });
  const text = await res.text();
  let parsed = null;
  try {
    parsed = text ? JSON.parse(text) : null;
  } catch {
    parsed = null;
  }
  if (!res.ok || !parsed?.access_token) {
    throw new Error(parsed?.error_description || parsed?.message || `token exchange failed (HTTP ${res.status})`);
  }
  return parsed;
}

/** Exchanges the real engine's authorization code for a real access token,
 * authenticated via OUR OWN PKCE verifier (the one generated for the
 * Gitea leg in buildAuthorizeUrl above -- not the MCP client's). */
export async function exchangeCode({ code, codeVerifier }) {
  const body = await tokenRequest({ grant_type: "authorization_code", code, redirect_uri: REDIRECT_URI, code_verifier: codeVerifier });
  return { accessToken: body.access_token, refreshToken: body.refresh_token ?? null, expiresIn: body.expires_in ?? null, scope: GRANTED_SCOPE };
}

/** Relays a refresh_token grant straight to the engine's own token
 * endpoint -- this service never needs to look anything up for a refresh,
 * the real engine refresh_token carries all the state. */
export async function refreshAccessToken({ refreshToken }) {
  const body = await tokenRequest({ grant_type: "refresh_token", refresh_token: refreshToken });
  return { accessToken: body.access_token, refreshToken: body.refresh_token ?? refreshToken, expiresIn: body.expires_in ?? null, scope: GRANTED_SCOPE };
}
