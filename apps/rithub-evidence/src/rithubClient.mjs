// Thin client over the Rithub REST API -- copied from
// apps/rithub-approvals/src/rithubClient.mjs (matching this codebase's
// existing no-shared-package-yet convention for small pm2 services on this
// box). Every mutating call forwards the caller's own Rithub access token;
// this service never holds a credential of its own.

export class ApiError extends Error {
  constructor(status, body) {
    super(typeof body === "string" ? body : body?.message || `Rithub API answered ${status}`);
    this.status = status;
    this.body = body;
  }
}

export function makeClient({ baseUrl, token, cookie, fetchImpl = fetch }) {
  const root = baseUrl.replace(/\/$/, "");
  async function call(method, path, { query } = {}) {
    const url = new URL(root + "/api/v1" + path);
    if (query) for (const [k, v] of Object.entries(query)) if (v !== undefined && v !== null && v !== "") url.searchParams.set(k, v);
    const headers = { "User-Agent": "rithub-evidence/0.1" };
    if (token) headers.Authorization = `token ${token}`;
    // Same-origin cookie forward (apps/rithub-limits's src/ritSession.mjs
    // documents why a cookie-forward to this API works on this engine
    // build) -- lets a signed-in browser's GET for a private repo's
    // evidence resolve real read-permission with no token at all.
    else if (cookie) headers.Cookie = cookie;
    const res = await fetchImpl(url, { method, headers, signal: AbortSignal.timeout(8000) });
    const contentType = res.headers.get("content-type") || "";
    const text = await res.text();
    const body = contentType.includes("application/json") && text ? JSON.parse(text) : text;
    if (!res.ok) throw new ApiError(res.status, body);
    return body;
  }
  return { get: (path, opts) => call("GET", path, opts) };
}

/** Resolves the signed-in login + whether they can push/admin a repo, for
 * one bearer token -- the one permission check every mutating evidence
 * route needs (RIT write-access check, task scope item 1). */
export async function resolveCallerAndRepoPerms({ baseUrl, token, owner, repo }) {
  if (!token) return { login: null, canPush: false, repoInfo: null };
  const api = makeClient({ baseUrl, token });
  const me = await api.get("/user").catch(() => null);
  if (!me?.login) return { login: null, canPush: false, repoInfo: null };
  const repoInfo = await api.get(`/repos/${owner}/${repo}`).catch(() => null);
  const canPush = Boolean(repoInfo?.permissions?.push || repoInfo?.permissions?.admin);
  return { login: me.login, canPush, repoInfo };
}

/** Resolves whether the current caller (bearer token, or else a forwarded
 * browser session cookie) can at least READ a repo -- used to gate the
 * GET routes the Changes v1 panel calls. Public repos always resolve
 * readable with no credential at all; a private repo needs either a
 * token or a cookie that the engine itself recognizes as having pull
 * access. Never throws -- an API error just means "can't confirm read
 * access", which the caller treats as "not readable". */
export async function resolveReadAccess({ baseUrl, token, cookie, owner, repo }) {
  const api = makeClient({ baseUrl, token, cookie });
  try {
    const repoInfo = await api.get(`/repos/${owner}/${repo}`);
    const isPrivate = Boolean(repoInfo?.private);
    if (!isPrivate) return { readable: true, repoInfo };
    const canRead = Boolean(repoInfo?.permissions?.pull || repoInfo?.permissions?.push || repoInfo?.permissions?.admin);
    return { readable: canRead, repoInfo };
  } catch {
    return { readable: false, repoInfo: null };
  }
}

/** PR head/commit shas for the "evidence by pull number" convenience
 * route -- lets the panel ask by PR number without resolving a sha
 * itself. Public repos resolve with no credential; private repos need the
 * same token/cookie the read-access check above uses (same `api` call --
 * a 403/404 here means "not readable", handled by the caller the same way
 * as resolveReadAccess). */
export async function listPullCommitShas({ baseUrl, token, cookie, owner, repo, number }) {
  const api = makeClient({ baseUrl, token, cookie });
  const pull = await api.get(`/repos/${owner}/${repo}/pulls/${number}`).catch(() => null);
  if (!pull) return null;
  const shas = new Set();
  if (pull.head?.sha) shas.add(pull.head.sha);
  if (pull.merge_base) shas.add(pull.merge_base);
  const commits = await api.get(`/repos/${owner}/${repo}/pulls/${number}/commits`).catch(() => []);
  for (const c of Array.isArray(commits) ? commits : []) if (c?.sha) shas.add(c.sha);
  return Array.from(shas);
}
