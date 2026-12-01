// Resolves "who is actually signed in" for a request that only carries a
// browser cookie.
//
// CORRECTION (2026-11-30, live-verified against the real deployed engine):
// this originally forwarded the cookie to GET /api/v1/user on the theory
// that "the engine's API accepts the same web session cookie the browser
// already sent". That is false for this engine version -- confirmed live
// with a real logged-in session cookie against both the public domain and
// the loopback port: /api/v1/user always answered 401 "token is required",
// never the user. the engine's own API auth group for /api/v1/* is
// OAuth2 + HTTPSign + Basic (+ ReverseProxy if enabled) -- plain session
// cookies are deliberately not in that list; only *web* routes (not under
// /api/v1) read the session. There is no official read-only "whoami" web
// JSON endpoint, so this resolves the login from the dashboard page's own
// title, which the engine already renders only for a signed-in request
// (custom/templates/custom/head_navbar.tmpl's upstream base renders
// "{{.SignedUser.Name}} - Dashboard - {{AppName}}"; an anonymous request
// gets the plain "{{AppName}}" title instead) -- the same kind of
// HTML-scrape this codebase already relies on elsewhere (e.g. scraping the
// login form's _csrf value), not a new category of fragility.
//
// Why this exists at all: the /billing/status route used to trust a
// client-supplied `?login=` query param outright, which let anyone query
// any other Rithub username's Pro/Free/revoked/on_hold state with a single
// unauthenticated GET (usernames are public -- every repo and profile page
// shows one). This module makes the route answer only for the login the
// request's own session cookie proves, never a client-asserted one.

const RITHUB_BASE_URL = process.env.RITHUB_BASE_URL || "https://rithub.dev";

// Matches the dashboard title format above; "Rithub" itself (the
// signed-out title, {{AppName}} with no " - Dashboard - " suffix) never
// matches this, by construction.
const DASHBOARD_TITLE_RE = /<title>([^<]+) - Dashboard - [^<]*<\/title>/;

/**
 * @param {import('node:http').IncomingMessage} req
 * @returns {Promise<string|null>} the signed-in Rithub login, or null if
 *   there is no valid session (never throws -- callers must treat null as
 *   "not signed in", the safe default).
 */
export async function resolveSignedInLogin(req) {
  const cookie = req.headers.cookie;
  if (!cookie) return null;
  try {
    const res = await fetch(`${RITHUB_BASE_URL}/`, {
      headers: { Cookie: cookie, "User-Agent": "rithub-billing/0.1" },
      signal: AbortSignal.timeout(2000),
    });
    if (!res.ok) return null;
    const html = await res.text();
    const match = DASHBOARD_TITLE_RE.exec(html);
    const login = match?.[1]?.trim();
    return login ? login : null;
  } catch {
    // Network error, timeout, or the engine down -- fail closed (not signed in),
    // never fail open into "treat the client's claim as true".
    return null;
  }
}
