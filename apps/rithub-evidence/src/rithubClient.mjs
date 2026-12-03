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
    // NOT a cookie forward: found live 2026-12-03 (proving the evidence
    // hook end to end against a real private repo) that `/api/v1` does
    // NOT honor a forwarded browser session cookie on this engine build
    // at all -- it answers as if signed out (a plain 404 on a private
    // repo, same as no credential), matching what
    // apps/rithub-limits's (and rithub-billing's) src/ritSession.mjs
    // already documented for `/api/v1/user` specifically. Before this
    // fix, every private-repo evidence GET from a signed-in browser
    // silently rendered nothing -- not an error, just an absent section,
    // since the panel's own fetch treats any non-200 as "nothing to
    // render" (`footer.tmpl`). `resolveReadAccess`/`listPullCommitShas`
    // below now use the engine's own HTML routes for the cookie-only
    // path instead, which DO honor the cookie correctly (confirmed live).
    const res = await fetchImpl(url, { method, headers, signal: AbortSignal.timeout(8000) });
    const contentType = res.headers.get("content-type") || "";
    const text = await res.text();
    const body = contentType.includes("application/json") && text ? JSON.parse(text) : text;
    if (!res.ok) throw new ApiError(res.status, body);
    return body;
  }
  return { get: (path, opts) => call("GET", path, opts) };
}

/** Fetches one of the engine's own HTML (or diff/patch) routes with a
 * forwarded browser session cookie -- the one pattern that actually
 * works for a cookie-only caller on this engine build (see the comment
 * above `call`). Returns the response, never throws for a non-2xx (the
 * caller decides what a 404 vs 200 means). */
async function fetchHtmlWithCookie({ baseUrl, cookie, path, fetchImpl = fetch }) {
  return fetchImpl(`${baseUrl.replace(/\/$/, "")}${path}`, {
    headers: { Cookie: cookie, "User-Agent": "rithub-evidence/0.1" },
    signal: AbortSignal.timeout(8000),
  });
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
 * token (checked via the real `/api/v1`, which honors tokens correctly)
 * or a cookie (checked by loading the repo's own HTML page, since
 * `/api/v1` does not honor a forwarded cookie on this engine build --
 * see `makeClient`'s comment). Never throws -- a failure just means
 * "can't confirm read access", which the caller treats as "not
 * readable". */
export async function resolveReadAccess({ baseUrl, token, cookie, owner, repo }) {
  if (token) {
    const api = makeClient({ baseUrl, token });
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
  if (cookie) {
    try {
      const res = await fetchHtmlWithCookie({ baseUrl, cookie, path: `/${owner}/${repo}` });
      return { readable: res.ok, repoInfo: null };
    } catch {
      return { readable: false, repoInfo: null };
    }
  }
  // No credential at all -- only a public repo can resolve readable.
  const api = makeClient({ baseUrl });
  try {
    const repoInfo = await api.get(`/repos/${owner}/${repo}`);
    return { readable: !repoInfo?.private, repoInfo };
  } catch {
    return { readable: false, repoInfo: null };
  }
}

const COMMIT_LINK_RE_SUFFIX = /href="\/OWNER\/REPO\/commit\/([0-9a-f]{40})"/.source;

/** PR head/commit shas for the "evidence by pull number" convenience
 * route -- lets the panel ask by PR number without resolving a sha
 * itself. A bearer token goes through the real `/api/v1` (unaffected by
 * the cookie issue above). A cookie-only caller can't use `/api/v1` at
 * all here either, so this scrapes the real commit shas straight off the
 * PR's own HTML page instead (`href="/owner/repo/commit/<40-hex>"`
 * anchors, present in every commit-timeline entry that page renders) --
 * the same "the HTML route honors the cookie, the JSON one doesn't"
 * pattern as `resolveReadAccess`. `owner`/`repo` are already validated
 * against a `[A-Za-z0-9._-]` allowlist by the HTTP layer before reaching
 * here, so they're safe to interpolate into a regex literally. */
export async function listPullCommitShas({ baseUrl, token, cookie, owner, repo, number }) {
  if (!token && cookie) {
    try {
      const res = await fetchHtmlWithCookie({ baseUrl, cookie, path: `/${owner}/${repo}/pulls/${number}` });
      if (!res.ok) return null;
      const html = await res.text();
      const re = new RegExp(COMMIT_LINK_RE_SUFFIX.replace("OWNER", owner).replace("REPO", repo), "g");
      const shas = new Set();
      let match;
      while ((match = re.exec(html))) shas.add(match[1]);
      return Array.from(shas);
    } catch {
      return null;
    }
  }
  const api = makeClient({ baseUrl, token });
  const pull = await api.get(`/repos/${owner}/${repo}/pulls/${number}`).catch(() => null);
  if (!pull) return null;
  const shas = new Set();
  if (pull.head?.sha) shas.add(pull.head.sha);
  if (pull.merge_base) shas.add(pull.merge_base);
  const commits = await api.get(`/repos/${owner}/${repo}/pulls/${number}/commits`).catch(() => []);
  for (const c of Array.isArray(commits) ? commits : []) if (c?.sha) shas.add(c.sha);
  return Array.from(shas);
}
