// Wraps the SAME real engine OAuth2 "Rit CLI" application every other
// rithub-* service uses for a one-time, no-pasted-token consent (client_id
// confirmed live, id 5, non-confidential/PKCE -- now carrying a 4th
// redirect_uri, https://rithub.dev/export/oauth/callback, added 2026-12-01
// alongside the existing device/loopback/approvals ones).
const RITHUB_BASE_URL = (process.env.RITHUB_BASE_URL || "https://rithub.dev").replace(/\/+$/, "");
const CLIENT_ID = process.env.RITHUB_EXPORT_OAUTH_CLIENT_ID || "";
const REDIRECT_URI = `${RITHUB_BASE_URL}/export/oauth/callback`;

// MUST match apps/rithub-device-auth's GRANTED_SCOPE exactly. the engine stores
// one grant per (app, user) -- a narrower scope list on the same app for
// the same user produced a real, live `server_error: a grant exists with
// different scope` while building the "New agent token" button
// (apps/rithub-approvals/src/ritOAuth.mjs's header comment has the full
// story); this file picked that up as a known trap and avoided it instead
// of re-discovering it a third time.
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
