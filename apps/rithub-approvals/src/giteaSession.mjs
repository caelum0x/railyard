// Resolves "who is actually signed in" for a request that only carries a
// browser cookie. Copied verbatim from
// apps/rithub-outage-protect/src/giteaSession.mjs (which itself copied it
// from apps/rithub-billing/src/giteaSession.mjs) rather than imported,
// matching this codebase's existing no-shared-package-yet convention for
// small pm2 services on this box. Any future fix to the real bug here
// should land in every copy.
const RITHUB_BASE_URL = process.env.RITHUB_BASE_URL || "https://rithub.dev";

const DASHBOARD_TITLE_RE = /<title>([^<]+) - Dashboard - [^<]*<\/title>/;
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
      headers: { Cookie: cookie, "User-Agent": "rithub-approvals/0.1" },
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
