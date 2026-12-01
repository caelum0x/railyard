// Thin client over the Rithub REST API -- copied from
// apps/rithub-mcp/src/rithubApi.mjs (matching this codebase's existing
// no-shared-package-yet convention for small pm2 services on this box).
// Every call forwards the caller's own Rithub access token; this service
// never holds a credential of its own -- see README "Why no stored admin
// token" for why that is a deliberate design choice, not a gap.

export class ApiError extends Error {
  constructor(status, body) {
    super(typeof body === "string" ? body : body?.message || `Rithub API answered ${status}`);
    this.status = status;
    this.body = body;
  }
}

export function makeClient({ baseUrl, token, fetchImpl = fetch }) {
  const root = baseUrl.replace(/\/$/, "");
  async function call(method, path, { query, json } = {}) {
    const url = new URL(root + "/api/v1" + path);
    if (query) for (const [k, v] of Object.entries(query)) if (v !== undefined && v !== null && v !== "") url.searchParams.set(k, v);
    const headers = { "User-Agent": "rithub-approvals/0.1" };
    if (token) headers.Authorization = `token ${token}`;
    if (json !== undefined) headers["Content-Type"] = "application/json";
    const res = await fetchImpl(url, { method, headers, body: json !== undefined ? JSON.stringify(json) : undefined, signal: AbortSignal.timeout(8000) });
    const contentType = res.headers.get("content-type") || "";
    const text = await res.text();
    const body = contentType.includes("application/json") && text ? JSON.parse(text) : text;
    if (!res.ok) throw new ApiError(res.status, body);
    return body;
  }
  return {
    get: (path, opts) => call("GET", path, opts),
    post: (path, json, opts) => call("POST", path, { ...opts, json }),
    del: (path, opts) => call("DELETE", path, opts),
  };
}

/** Resolves the signed-in login + whether they can push/admin a repo, for
 * one bearer token -- the one permission check every mutating route here
 * needs, shared so it is asked the same way everywhere. */
export async function resolveCallerAndRepoPerms({ baseUrl, token, owner, repo }) {
  if (!token) return { login: null, canPush: false, repoInfo: null };
  const api = makeClient({ baseUrl, token });
  const me = await api.get("/user").catch(() => null);
  if (!me?.login) return { login: null, canPush: false, repoInfo: null };
  const repoInfo = await api.get(`/repos/${owner}/${repo}`).catch(() => null);
  const canPush = Boolean(repoInfo?.permissions?.push || repoInfo?.permissions?.admin);
  return { login: me.login, canPush, repoInfo };
}

/** Just "who is this" -- no repo in scope yet (used by the RIT-ACT gap-1
 * agent-session mark route, which is per-token, not per-repo). */
export async function resolveCallerLogin({ baseUrl, token }) {
  if (!token) return null;
  const api = makeClient({ baseUrl, token });
  const me = await api.get("/user").catch(() => null);
  return me?.login || null;
}
