// Thin admin client over Rithub's own REST API (the engine behind
// rithub.dev), using one shared admin-scope token plus the engine's documented
// `sudo` query parameter to act as the signed-in user whose request this
// service is handling. `sudo` is the same impersonation mechanism
// apps/rithub-mcp already relies on (see its own RITHUB_ADMIN_TOKEN
// comments) -- confirmed live against this build 2026-11-30:
// `GET /api/v1/user?sudo=caelum0x` with the admin token returns
// caelum0x's own identity, not the admin's.
//
// This service never asks a user for a Rithub token -- only their own
// signed-in browser session (via ritSession.mjs) and, separately, a
// GitHub token for the one external system being mirrored to.

export class RithubAdminError extends Error {
  constructor(status, body) {
    super(typeof body === "string" ? body : body?.message || `Rithub API answered ${status}`);
    this.status = status;
    this.body = body;
  }
}

export function makeAdminClient({ baseUrl, adminToken, fetchImpl = fetch }) {
  const root = baseUrl.replace(/\/$/, "");
  async function call(method, path, { sudo, json } = {}) {
    const url = new URL(root + "/api/v1" + path);
    if (sudo) url.searchParams.set("sudo", sudo);
    const headers = { "User-Agent": "rithub-outage-protect/0.1" };
    if (adminToken) headers.Authorization = `token ${adminToken}`;
    if (json !== undefined) headers["Content-Type"] = "application/json";
    const res = await fetchImpl(url, {
      method,
      headers,
      body: json !== undefined ? JSON.stringify(json) : undefined,
      signal: AbortSignal.timeout(15000),
    });
    const contentType = res.headers.get("content-type") || "";
    const text = await res.text();
    const body = contentType.includes("application/json") && text ? JSON.parse(text) : text;
    if (!res.ok) throw new RithubAdminError(res.status, body);
    return body;
  }
  return {
    get: (path, opts) => call("GET", path, opts),
    post: (path, json, opts) => call("POST", path, { ...opts, json }),
    del: (path, opts) => call("DELETE", path, opts),
  };
}

// Hard cap on pages read per request -- a real user will never own 1000+
// repos; this just bounds worst-case work if something is ever wrong with
// the stop condition below, same defensive shape as bulk-migrate.sh's own
// paginated loops.
const MAX_REPO_PAGES = 20;

/** Every repo the given login owns (private included, via sudo), paginated. */
export async function listOwnRepos(admin, login) {
  const out = [];
  for (let page = 1; page <= MAX_REPO_PAGES; page++) {
    const batch = await admin.get(`/user/repos?limit=50&page=${page}`, { sudo: login });
    if (!Array.isArray(batch) || batch.length === 0) break;
    out.push(...batch);
    if (batch.length < 50) break;
  }
  return out;
}

export async function listPushMirrors(admin, login, repo) {
  try {
    return await admin.get(`/repos/${encodeURIComponent(login)}/${encodeURIComponent(repo)}/push_mirrors`, { sudo: login });
  } catch (err) {
    if (err instanceof RithubAdminError && err.status === 404) return [];
    throw err;
  }
}

export async function createPushMirror(admin, login, repo, { remoteAddress, remoteUsername, remotePassword, interval = "10m0s", syncOnCommit = true }) {
  return admin.post(
    `/repos/${encodeURIComponent(login)}/${encodeURIComponent(repo)}/push_mirrors`,
    {
      remote_address: remoteAddress,
      remote_username: remoteUsername,
      remote_password: remotePassword,
      interval,
      sync_on_commit: syncOnCommit,
    },
    { sudo: login },
  );
}

export async function deletePushMirror(admin, login, repo, remoteName) {
  return admin.del(`/repos/${encodeURIComponent(login)}/${encodeURIComponent(repo)}/push_mirrors/${encodeURIComponent(remoteName)}`, { sudo: login });
}
