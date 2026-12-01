// Thin client over the Rithub REST API, scoped to exactly what the export
// job needs to read -- every call forwards the human's own access token
// (same stance as every other rithub-* service: this one never holds an
// admin/shared credential either). Loopback to the engine, not the public
// domain -- see ecosystem.config.cjs's header comment for why.
const ENGINE_HOST = process.env.RITHUB_ENGINE_HOST || "127.0.0.1";
const ENGINE_PORT = process.env.RITHUB_ENGINE_PORT || "3350";
const ENGINE_BASE = `http://${ENGINE_HOST}:${ENGINE_PORT}`;
const PAGE_LIMIT = 50;
const MAX_PAGES = 200; // 10,000 items/collection ceiling -- a real safety valve, not expected to bite

export class ApiError extends Error {
  constructor(status, body) {
    super(typeof body === "string" ? body : body?.message || `Rithub API answered ${status}`);
    this.status = status;
    this.body = body;
  }
}

function makeClient(token) {
  async function call(method, path, { query } = {}) {
    const url = new URL(ENGINE_BASE + path);
    if (query) for (const [k, v] of Object.entries(query)) if (v !== undefined && v !== null && v !== "") url.searchParams.set(k, v);
    const headers = { "User-Agent": "rithub-export/0.1" };
    if (token) headers.Authorization = `token ${token}`;
    const res = await fetch(url, { method, headers, signal: AbortSignal.timeout(20_000) });
    const contentType = res.headers.get("content-type") || "";
    const text = await res.text();
    const body = contentType.includes("application/json") && text ? JSON.parse(text) : text;
    if (!res.ok) throw new ApiError(res.status, body);
    return body;
  }
  return { get: (path, opts) => call("GET", path, opts) };
}

async function paginate(api, path, extraQuery = {}) {
  const out = [];
  for (let page = 1; page <= MAX_PAGES; page++) {
    const body = await api.get(path, { query: { ...extraQuery, page, limit: PAGE_LIMIT } });
    if (!Array.isArray(body) || body.length === 0) break;
    out.push(...body);
    if (body.length < PAGE_LIMIT) break;
  }
  return out;
}

export async function resolveCallerLogin({ token }) {
  if (!token) return null;
  const api = makeClient(token);
  const me = await api.get("/api/v1/user").catch(() => null);
  return me?.login || null;
}

/** Every repo the signed-in account owns (public + private). Scope note
 * (documented, not a bug): this is "every repo this account owns", not
 * every repo it merely has access to via an org or a collaborator grant --
 * an account-level export backing up someone else's org repo would be the
 * wrong default; organization export is a natural follow-up, not this
 * pass's job. */
export async function listOwnedRepos({ token, login }) {
  return paginate(makeClient(token), `/api/v1/users/${encodeURIComponent(login)}/repos`);
}

export async function listIssues({ token, owner, repo }) {
  return paginate(makeClient(token), `/api/v1/repos/${encodeURIComponent(owner)}/${encodeURIComponent(repo)}/issues`, { state: "all", type: "issues" });
}

export async function listPulls({ token, owner, repo }) {
  return paginate(makeClient(token), `/api/v1/repos/${encodeURIComponent(owner)}/${encodeURIComponent(repo)}/pulls`, { state: "all" });
}

export async function listIssueComments({ token, owner, repo, index }) {
  return paginate(makeClient(token), `/api/v1/repos/${encodeURIComponent(owner)}/${encodeURIComponent(repo)}/issues/${index}/comments`);
}

export async function listReleases({ token, owner, repo }) {
  return paginate(makeClient(token), `/api/v1/repos/${encodeURIComponent(owner)}/${encodeURIComponent(repo)}/releases`);
}
