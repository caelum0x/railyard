// Who may read which repo. This service never decides access itself: it asks
// the Rithub server with the caller's own credentials and trusts the answer.
// - API token callers (`rit` CLI, agents): `Authorization: token <t>` is
//   forwarded to /api/v1/repos/{owner}/{repo} (200 = readable).
// - Browser sessions: the cookie is forwarded to the repo's own web page
//   (200 = readable). Cookie-forwarding to /api/v1 does not work on this
//   server build (see apps/rithub-billing/src/ritSession.mjs), so the web
//   page is the honest check for cookies.
// - Anonymous callers: same checks with no credentials, so public repos only.

const RITHUB_BASE_URL = process.env.RITHUB_BASE_URL || "https://rithub.dev";
const NAME_RE = /^[A-Za-z0-9_.-]{1,100}$/;
const UA = "rithub-code-search/0.1";

export function isValidRepoRef(owner, repo) {
  return NAME_RE.test(owner) && NAME_RE.test(repo) && !owner.startsWith(".") && !repo.startsWith(".");
}

/** Credentials to forward, from the incoming request. */
export function callerCredentials(req) {
  const auth = req.headers.authorization;
  return {
    authorization: typeof auth === "string" && /^(token|bearer) \S+$/i.test(auth) ? auth : null,
    cookie: typeof req.headers.cookie === "string" ? req.headers.cookie : null,
  };
}

/** @returns {Promise<{owner:string, repo:string, defaultBranch:string}|null>} null when the caller cannot read it. */
export async function readableRepo(owner, repo, creds) {
  if (!isValidRepoRef(owner, repo)) return null;
  const path = `${encodeURIComponent(owner)}/${encodeURIComponent(repo)}`;
  try {
    if (creds.authorization || !creds.cookie) {
      const headers = { "User-Agent": UA, Accept: "application/json" };
      if (creds.authorization) headers.Authorization = creds.authorization;
      const res = await fetch(`${RITHUB_BASE_URL}/api/v1/repos/${path}`, { headers, signal: AbortSignal.timeout(4000) });
      if (res.status !== 200) return null;
      const body = await res.json();
      const [o, r] = String(body.full_name || `${owner}/${repo}`).split("/");
      return { owner: o, repo: r, defaultBranch: body.default_branch || "main", empty: Boolean(body.empty) };
    }
    const res = await fetch(`${RITHUB_BASE_URL}/${path}`, {
      headers: { "User-Agent": UA, Cookie: creds.cookie },
      redirect: "manual",
      signal: AbortSignal.timeout(4000),
    });
    if (res.status !== 200) return null;
    await res.arrayBuffer();
    return { owner, repo, defaultBranch: null, empty: false };
  } catch {
    return null;
  }
}

/**
 * Repos to search when no repo is given: everything the caller can list via
 * /api/v1/repos/search with their own token (public only without one),
 * most recently updated first.
 */
export async function listSearchableRepos(creds, limit) {
  const headers = { "User-Agent": UA, Accept: "application/json" };
  if (creds.authorization) headers.Authorization = creds.authorization;
  const res = await fetch(`${RITHUB_BASE_URL}/api/v1/repos/search?sort=updated&order=desc&limit=${limit}`, {
    headers,
    signal: AbortSignal.timeout(5000),
  });
  if (res.status !== 200) throw new Error(`repo list failed (HTTP ${res.status})`);
  const body = await res.json();
  return (body.data || [])
    .filter((r) => !r.empty && r.full_name)
    .map((r) => {
      const [owner, repo] = r.full_name.split("/");
      return { owner, repo, defaultBranch: r.default_branch || "main", empty: false };
    })
    .filter((r) => isValidRepoRef(r.owner, r.repo));
}
