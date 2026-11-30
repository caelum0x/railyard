// Resolves "who is actually signed in" for a request that only carries a
// browser cookie, by forwarding that cookie to Rithub's own
// GET /api/v1/user (Gitea's API accepts the same web session cookie the
// browser already sent -- this is how Gitea's own embedded Swagger "try it
// out" authenticates, no separate token needed).
//
// Why this exists: the /billing/status route used to trust a client-supplied
// `?login=` query param outright, which let anyone query any other Rithub
// username's Pro/Free/revoked/on_hold state with a single unauthenticated
// GET (usernames are public -- every repo and profile page shows one). This
// module makes the route answer only for the login the request's own
// session cookie proves, never a client-asserted one.

const RITHUB_BASE_URL = process.env.RITHUB_BASE_URL || "https://rithub.dev";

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
    const res = await fetch(`${RITHUB_BASE_URL}/api/v1/user`, {
      headers: { Cookie: cookie, "User-Agent": "rithub-billing/0.1" },
      signal: AbortSignal.timeout(2000),
    });
    if (!res.ok) return null;
    const body = await res.json();
    return typeof body?.login === "string" && body.login ? body.login : null;
  } catch {
    // Network error, timeout, or Gitea down -- fail closed (not signed in),
    // never fail open into "treat the client's claim as true".
    return null;
  }
}
