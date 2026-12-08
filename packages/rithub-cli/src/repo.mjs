// `rit clone`, `rit repo create`, `rit push` -- the gh-style commands the
// task was filed over (`rit clone homeplan` had no CLI to run at all).
// Shares `setGitRemote`/`currentBranch` with `src/init.mjs`'s `rit init`
// rather than re-implementing them.
import { CliError, setGitRemote, currentBranch } from "./init.mjs";
import { resolveSession } from "./config.mjs";
// push-approval.mjs also imports gitAuthedArgs from this file -- a
// circular import, but a safe one: both sides only reference the other's
// export from inside a function body, never at module-evaluation time, so
// Node's ESM loader resolves it with no ordering issue.
import { stageHeldPush, protectedBranches } from "./push-approval.mjs";
import { pushWithGatewayTimeoutRetry } from "./largePushRetry.mjs";
import { tryInstantWorkspace } from "./workspace.mjs";

const NAME_RE = /^[A-Za-z0-9._-]{1,100}$/;

function basename(path) {
  return path.replace(/\/+$/, "").split("/").pop() || "repo";
}

function sanitizeRepoName(name) {
  return typeof name === "string" && NAME_RE.test(name) ? name : null;
}

async function apiCall(io, apiUrl, path, init, token) {
  const headers = {
    accept: "application/json",
    "user-agent": "rithub-cli",
    ...(init?.body ? { "content-type": "application/json" } : {}),
    ...(token ? { authorization: `token ${token}` } : {}),
  };
  const res = await io.fetchImpl(`${apiUrl}${path}`, { ...init, headers });
  const text = await res.text();
  let body = null;
  try {
    body = text ? JSON.parse(text) : null;
  } catch {
    body = { message: text.slice(0, 200) };
  }
  return { status: res.status, body };
}

/** Git args for an authenticated one-shot call: the token rides on
 * `http.extraHeader`, passed via `-c` on this single invocation only -- it
 * is never written to `.git/config` (verified live, 2026-11-30: cloning a
 * private repo this way leaves no token/header in the resulting repo's
 * config). `credential.helper=` (empty) is set alongside it so a cached OS
 * credential (osxkeychain etc.) never silently substitutes a different
 * identity than the one `rit login` chose. */
export function gitAuthedArgs(token, args) {
  return token ? ["-c", "credential.helper=", "-c", `http.extraHeader=Authorization: token ${token}`, ...args] : args;
}

/** Splits `owner/repo` or a bare `repo` (resolved against the logged-in
 * user) into `{ owner, repo }`. Returns `null` if it can't be resolved
 * (bare name with nobody logged in, or a malformed target). */
export function parseTarget(target, fallbackOwner) {
  if (typeof target !== "string" || target.length === 0) return null;
  const parts = target.split("/").filter(Boolean);
  if (parts.length === 2 && NAME_RE.test(parts[0]) && NAME_RE.test(parts[1])) return { owner: parts[0], repo: parts[1] };
  if (parts.length === 1 && NAME_RE.test(parts[0])) return fallbackOwner ? { owner: fallbackOwner, repo: parts[0] } : null;
  return null;
}

/** `rit clone <owner/repo|repo> [dir]`: looks the repo up first (so a 404 or
 * a private repo this token can't see gets a clear message, not git's own
 * cryptic "could not read Username" prompt-timeout), then does the real
 * `git clone` with the token on `http.extraHeader` only if one is set --
 * an anonymous clone of a public repo works with no login at all, same as
 * plain `git clone` always did. */
export async function runClone(options, io) {
  const session = resolveSession(io, { apiUrl: options.apiUrl });
  const apiUrl = session?.apiUrl ?? (options.apiUrl ?? io.env.RITHUB_API_URL ?? "https://rithub.dev").replace(/\/+$/, "");
  const target = parseTarget(options.target, session?.username);
  if (!target) {
    throw new CliError(
      session
        ? `"${options.target}" doesn't look like a repo -- use a bare name or owner/repo`
        : `"${options.target}" has no owner -- run \`rit login\` first, or pass owner/repo`,
      { code: "invalid_argument" }
    );
  }

  const { status, body } = await apiCall(io, apiUrl, `/api/v1/repos/${encodeURIComponent(target.owner)}/${encodeURIComponent(target.repo)}`, { method: "GET" }, session?.token);
  if (status === 404) {
    // Rithub answers a private repo you can't see with
    // a plain 404, same as a repo that doesn't exist at all -- there's no
    // way to tell those apart from the HTTP response alone. But "not signed
    // in at all" is a distinct, more useful thing to say than that, and we
    // do know that case for certain.
    throw new CliError(
      session
        ? `${target.owner}/${target.repo} was not found (or ${session.username}'s token can't see it)`
        : `not signed in, and ${target.owner}/${target.repo} was not found while signed out -- if it's private, run \`rit login\` first (or set RITHUB_TOKEN), then retry`,
      { code: "not_found" }
    );
  }
  if (status !== 200) throw new CliError(`could not look up ${target.owner}/${target.repo} (HTTP ${status}): ${body?.message ?? "unknown error"}`, { code: "network_error" });

  const cloneUrl = body.clone_url ?? `${apiUrl}/${target.owner}/${target.repo}.git`;
  const dir = options.dir ?? target.repo;

  // Instant-workspace path (RIT, 2026-12-08): an agent session on a host
  // that has already warmed this repo's golden image gets an O(1) clove
  // clone instead of a fresh `git clone`, via `rit-workspace` (see
  // workspace.mjs's header comment for why this isn't a wrapper around
  // clove's own CLI). Opt-in (`RITHUB_WORKSPACES_ROOT` unset = untouched
  // behavior) and fails closed to the plain clone below on anything --
  // missing binary, cold cache, a clove-core error.
  if (!io.exists(dir)) {
    const instant = tryInstantWorkspace(io, {
      owner: target.owner,
      repo: target.repo,
      branch: options.branch ?? body.default_branch ?? "main",
      cloneUrl,
      token: session?.token,
    });
    if (instant) {
      const linked = io.run("ln", ["-s", instant.path, dir], io.cwd);
      if (linked.ok) {
        return { owner: target.owner, repo: target.repo, dir, html_url: body.html_url, private: !!body.private, instant: true, ready_ms: instant.wallMs };
      }
    }
  }

  const args = gitAuthedArgs(session?.token, ["clone", cloneUrl, dir]);
  const result = io.run("git", args, io.cwd);
  if (!result.ok) throw new CliError(`git clone failed: ${result.output.slice(-500)}`, { code: "git_failed" });

  return { owner: target.owner, repo: target.repo, dir, html_url: body.html_url, private: !!body.private };
}

/** `rit repo create <name> [--private] [--description <text>]`. */
export async function runRepoCreate(options, io) {
  const session = resolveSession(io, { apiUrl: options.apiUrl });
  if (!session) throw new CliError("not logged in -- run `rit login` first", { code: "not_logged_in" });
  const name = sanitizeRepoName(options.name);
  if (!name) throw new CliError("give a repo name using only letters, numbers, dots, dashes and underscores", { code: "invalid_argument" });

  const { status, body } = await apiCall(
    io,
    session.apiUrl,
    "/api/v1/user/repos",
    { method: "POST", body: JSON.stringify({ name, private: !!options.private, description: options.description ?? "", auto_init: false }) },
    session.token
  );
  if (status === 409) throw new CliError(`a repo named ${name} already exists`, { code: "already_exists" });
  if (status !== 201) throw new CliError(`could not create ${name} (HTTP ${status}): ${body?.message ?? "unknown error"}`, { code: "create_failed" });

  return { owner: session.username ?? body.owner?.login, repo: name, clone_url: body.clone_url, html_url: body.html_url };
}

/** `rit push`: creates the repo on Rithub if it doesn't exist yet (name =
 * the current directory's name), points a `rithub` remote at it (a
 * separate remote from `origin` on purpose -- a checkout that already has
 * a GitHub `origin` must not lose it), and pushes the current branch with
 * `-u`.
 *
 * Agent-session isolation + push approval (RIT-ACT, no change for a human
 * push -- i.e. `RITHUB_AGENT_SESSION_ID` unset -- which still does exactly
 * what it always did): when `RITHUB_AGENT_SESSION_ID` is set, the push
 * target is automatically `agent/<sessionId>` instead of the local branch
 * name, so two agent sessions pushing from the same token can never
 * collide on the same ref -- unless `--to <branch>` explicitly overrides
 * it. A push that is `--force`, or whose resolved target is a protected
 * branch (the repo's default branch, or `main`/`master`, or
 * `RITHUB_PROTECTED_BRANCHES`), is held for a human to approve instead of
 * landing directly -- see push-approval.mjs. */
export async function runPush(options, io) {
  const cwd = options.cwd ?? io.cwd;
  const session = resolveSession(io, { apiUrl: options.apiUrl });
  if (!session) throw new CliError("not logged in -- run `rit login` first", { code: "not_logged_in" });

  const inRepo = io.run("git", ["rev-parse", "--is-inside-work-tree"], cwd).ok;
  if (!inRepo) throw new CliError("not a git repository -- run this inside one (or `git init` first)", { code: "not_a_repo" });

  const name = sanitizeRepoName(options.name ?? basename(cwd));
  if (!name) throw new CliError("could not derive a repo name from this directory -- pass one explicitly with --name", { code: "invalid_argument" });

  const lookup = await apiCall(io, session.apiUrl, `/api/v1/repos/${encodeURIComponent(session.username)}/${encodeURIComponent(name)}`, { method: "GET" }, session.token);
  let repoInfo = lookup.body;
  if (lookup.status === 404) {
    const created = await apiCall(
      io,
      session.apiUrl,
      "/api/v1/user/repos",
      { method: "POST", body: JSON.stringify({ name, private: !!options.private, auto_init: false }) },
      session.token
    );
    if (created.status !== 201) throw new CliError(`could not create ${name} on Rithub (HTTP ${created.status}): ${created.body?.message ?? "unknown error"}`, { code: "create_failed" });
    repoInfo = created.body;
  } else if (lookup.status !== 200) {
    throw new CliError(`could not reach Rithub (HTTP ${lookup.status}): ${lookup.body?.message ?? "unknown error"}`, { code: "network_error" });
  }

  setGitRemote(io, cwd, repoInfo.clone_url, "rithub");
  const localBranch = currentBranch(io, cwd);
  if (!localBranch) throw new CliError("no commits yet -- commit something first", { code: "no_commits" });

  const sessionId = io.env.RITHUB_AGENT_SESSION_ID || null;
  const targetBranch = options.to || (sessionId ? `agent/${sessionId}` : localBranch);
  const needsApproval = Boolean(sessionId) && (Boolean(options.force) || protectedBranches(io, repoInfo.default_branch).has(targetBranch));

  if (needsApproval) {
    const approval = await stageHeldPush(io, {
      session,
      cwd,
      owner: session.username,
      repo: name,
      cloneUrl: repoInfo.clone_url,
      branch: targetBranch,
      forced: !!options.force,
      reason: options.reason,
      sessionId,
    });
    return { owner: session.username, repo: name, branch: targetBranch, created: lookup.status === 404, html_url: repoInfo.html_url, held: true, approval };
  }

  const pushArgs = gitAuthedArgs(
    session.token,
    ["push", ...(options.force ? ["--force"] : []), "-u", "rithub", targetBranch === localBranch ? localBranch : `${localBranch}:${targetBranch}`]
  );
  const result = await pushWithGatewayTimeoutRetry(io, pushArgs, cwd, {
    owner: session.username,
    repo: name,
    localBranch,
    targetBranch,
  });
  if (!result.ok) throw new CliError(`git push failed: ${result.output.slice(-900)}`, { code: "git_failed" });

  return { owner: session.username, repo: name, branch: targetBranch, created: lookup.status === 404, html_url: repoInfo.html_url, held: false, pushAttempts: result.attempts };
}
