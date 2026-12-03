// Resolves "who is actually signed in" for a request that only carries a
// browser cookie. Copied verbatim from apps/rithub-billing/src/ritSession.mjs
// (RIT-MON) rather than imported, matching this codebase's existing
// no-shared-package-yet convention for small pm2 services on this box --
// see that file's own header comment for the full "why a cookie-forward
// to /api/v1/user does not work on this engine build" explanation. Any
// future fix to the real bug here should land in both copies.

const RITHUB_BASE_URL = process.env.RITHUB_BASE_URL || "https://rithub.dev";

const DASHBOARD_TITLE_RE = /<title>([^<]+) - Dashboard - [^<]*<\/title>/;

/**
 * @param {import('node:http').IncomingMessage} req
 * @returns {Promise<string|null>} the signed-in Rithub login, or null.
 */
export async function resolveSignedInLogin(req) {
  const cookie = req.headers.cookie;
  if (!cookie) return null;
  try {
    const res = await fetch(`${RITHUB_BASE_URL}/`, {
      headers: { Cookie: cookie, "User-Agent": "rithub-limits/0.1" },
      signal: AbortSignal.timeout(2000),
    });
    if (!res.ok) return null;
    const html = await res.text();
    const match = DASHBOARD_TITLE_RE.exec(html);
    const login = match?.[1]?.trim();
    return login ? login : null;
  } catch {
    return null;
  }
}

// Same chrome-resolving helper the other add-on pages (/protect, /export)
// use, so /limits can show the exact same signed-in header/nav/footer.
const CSRF_RE = /name="_csrf" value="([^"]+)"/;
const AVATAR_RE = /class="ui avatar tw-align-middle tw-mr-1"\s+src="([^"]+)"/;

/**
 * @param {import('node:http').IncomingMessage} req
 * @returns {Promise<{login: string, csrfToken: string|null, avatarUrl: string|null}|null>}
 */
export async function resolveSignedInSession(req) {
  const cookie = req.headers.cookie;
  if (!cookie) return null;
  try {
    const res = await fetch(`${RITHUB_BASE_URL}/`, {
      headers: { Cookie: cookie, "User-Agent": "rithub-limits/0.1" },
      signal: AbortSignal.timeout(2000),
    });
    if (!res.ok) return null;
    const html = await res.text();
    const login = DASHBOARD_TITLE_RE.exec(html)?.[1]?.trim();
    if (!login) return null;
    const csrfToken = CSRF_RE.exec(html)?.[1] || null;
    const avatarUrl = AVATAR_RE.exec(html)?.[1] || null;
    return { login, csrfToken, avatarUrl };
  } catch {
    return null;
  }
}
