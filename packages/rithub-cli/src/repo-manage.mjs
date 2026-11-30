// `rit repo list/view/fork/delete/rename/edit/sync/import/archive` -- the
// rest of the gh-parity repo surface, alongside `rit repo create` and
// `rit clone`/`rit push` in src/repo.mjs. Kept in its own file (small
// files over one large one) since src/repo.mjs's `clone`/`create`/`push`
// already carry careful token-handling comments that don't need repeating
// nine more times.
import { CliError } from "./init.mjs";
import { parseTarget } from "./repo.mjs";
import { resolveSession } from "./config.mjs";
import { apiCall, buildQuery } from "./http.mjs";

function repoPath(owner, repo, suffix = "") {
  return `/api/v1/repos/${encodeURIComponent(owner)}/${encodeURIComponent(repo)}${suffix}`;
}

function session(io, options, { required = false } = {}) {
  const s = resolveSession(io, { apiUrl: options.apiUrl });
  if (required && !s) throw new CliError("not logged in -- run `rit login` first", { code: "not_logged_in" });
  return s;
}

function requireTarget(options, fallbackOwner) {
  const target = parseTarget(options.name, fallbackOwner);
  if (!target) throw new CliError(`"${options.name}" doesn't look like a repo -- use owner/repo${fallbackOwner ? " or a bare name" : ""}`, { code: "invalid_argument" });
  return target;
}

/** `rit repo list [owner] [--json]`: your own repos with no argument, an
 * owner's visible-to-you repos otherwise. */
export async function runRepoList(options, io) {
  const s = session(io, options);
  const apiUrl = s?.apiUrl ?? (options.apiUrl ?? io.env.RITHUB_API_URL ?? "https://rithub.dev").replace(/\/+$/, "");
  const path = options.owner ? `/api/v1/users/${encodeURIComponent(options.owner)}/repos` : "/api/v1/user/repos";
  if (!options.owner && !s) throw new CliError("not logged in -- run `rit login` first, or pass an owner: `rit repo list <owner>`", { code: "not_logged_in" });
  const { status, body } = await apiCall(io, apiUrl, path + buildQuery({ page: options.page, limit: options.limit ?? 50 }), { method: "GET" }, s?.token);
  if (status !== 200) throw new CliError(`could not list repos (HTTP ${status}): ${body?.message ?? "unknown error"}`, { code: "network_error" });
  return { repos: (body ?? []).map((repo) => ({ full_name: repo.full_name, private: repo.private, fork: repo.fork, html_url: repo.html_url })) };
}

export async function runRepoView(options, io) {
  const s = session(io, options);
  const apiUrl = s?.apiUrl ?? (options.apiUrl ?? io.env.RITHUB_API_URL ?? "https://rithub.dev").replace(/\/+$/, "");
  const target = requireTarget(options, s?.username);
  const { status, body } = await apiCall(io, apiUrl, repoPath(target.owner, target.repo), { method: "GET" }, s?.token);
  if (status !== 200) throw new CliError(`${target.owner}/${target.repo} was not found (HTTP ${status})`, { code: "not_found" });
  return { owner: target.owner, repo: target.repo, private: body.private, description: body.description, default_branch: body.default_branch, stars: body.stars_count, html_url: body.html_url };
}

export async function runRepoFork(options, io) {
  const s = session(io, options, { required: true });
  const target = requireTarget(options, s.username);
  const { status, body } = await apiCall(io, s.apiUrl, repoPath(target.owner, target.repo, "/forks"), { method: "POST", body: JSON.stringify({}) }, s.token);
  if (status !== 202 && status !== 201) throw new CliError(`could not fork ${target.owner}/${target.repo} (HTTP ${status}): ${body?.message ?? "unknown error"}`, { code: "create_failed" });
  return { owner: target.owner, repo: target.repo, forked_as: body.full_name, html_url: body.html_url };
}

/** `rit repo delete <owner/repo> --confirm`: no interactive y/N prompt on
 * purpose -- an agent with no TTY must not get stuck on one, same reasoning
 * as the `rit login` fix. `--confirm` is the deliberate, scriptable
 * stand-in for it. */
export async function runRepoDelete(options, io) {
  const s = session(io, options, { required: true });
  const target = requireTarget(options, s.username);
  if (!options.confirm) throw new CliError(`refusing to delete ${target.owner}/${target.repo} without --confirm`, { code: "invalid_argument" });
  const { status, body } = await apiCall(io, s.apiUrl, repoPath(target.owner, target.repo), { method: "DELETE" }, s.token);
  if (status !== 204 && status !== 200) throw new CliError(`could not delete ${target.owner}/${target.repo} (HTTP ${status}): ${body?.message ?? "unknown error"}`, { code: "delete_failed" });
  return { owner: target.owner, repo: target.repo, deleted: true };
}

export async function runRepoRename(options, io) {
  const s = session(io, options, { required: true });
  const target = requireTarget(options, s.username);
  if (!options.newName) throw new CliError("`rit repo rename` needs a new name: `rit repo rename <owner/repo> <new-name>`", { code: "invalid_argument" });
  const { status, body } = await apiCall(io, s.apiUrl, repoPath(target.owner, target.repo), { method: "PATCH", body: JSON.stringify({ name: options.newName }) }, s.token);
  if (status !== 200) throw new CliError(`could not rename ${target.owner}/${target.repo} (HTTP ${status}): ${body?.message ?? "unknown error"}`, { code: "update_failed" });
  return { owner: target.owner, repo: body.name, html_url: body.html_url };
}

export async function runRepoEdit(options, io) {
  const s = session(io, options, { required: true });
  const target = requireTarget(options, s.username);
  const patch = {};
  if (options.description !== undefined) patch.description = options.description;
  if (options.private) patch.private = true;
  if (options.public) patch.private = false;
  if (Object.keys(patch).length === 0) throw new CliError("`rit repo edit` needs --description, --private, or --public", { code: "invalid_argument" });
  const { status, body } = await apiCall(io, s.apiUrl, repoPath(target.owner, target.repo), { method: "PATCH", body: JSON.stringify(patch) }, s.token);
  if (status !== 200) throw new CliError(`could not edit ${target.owner}/${target.repo} (HTTP ${status}): ${body?.message ?? "unknown error"}`, { code: "update_failed" });
  return { owner: target.owner, repo: target.repo, private: body.private, description: body.description };
}

export async function runRepoArchive(options, io) {
  const s = session(io, options, { required: true });
  const target = requireTarget(options, s.username);
  const { status, body } = await apiCall(io, s.apiUrl, repoPath(target.owner, target.repo), { method: "PATCH", body: JSON.stringify({ archived: !options.unarchive }) }, s.token);
  if (status !== 200) throw new CliError(`could not ${options.unarchive ? "unarchive" : "archive"} ${target.owner}/${target.repo} (HTTP ${status}): ${body?.message ?? "unknown error"}`, { code: "update_failed" });
  return { owner: target.owner, repo: target.repo, archived: body.archived };
}

/** `rit repo sync <git-url> [--name <name>] [--private]`: creates a live
 * pull mirror of `<git-url>` on Rithub (`POST /repos/migrate` with
 * `mirror: true`) -- the repo stays in sync on its own; re-run
 * `rit repo sync-now <owner/repo>` to pull immediately instead of waiting
 * for the next scheduled sync. `rit repo import` is the same call with
 * `mirror: false` for a one-time copy instead. */
async function migrate(options, io, { mirror }) {
  const s = session(io, options, { required: true });
  if (!options.url) throw new CliError(`\`rit repo ${mirror ? "sync" : "import"}\` needs a source git URL: \`rit repo ${mirror ? "sync" : "import"} <git-url>\``, { code: "invalid_argument" });
  const repoName = options.name ?? options.url.replace(/\.git$/, "").split("/").pop();
  const { status, body } = await apiCall(
    io,
    s.apiUrl,
    "/api/v1/repos/migrate",
    { method: "POST", body: JSON.stringify({ clone_addr: options.url, repo_name: repoName, mirror, private: !!options.private, wiki: true, issues: true, labels: true, releases: true, milestones: true, pull_requests: true }) },
    s.token
  );
  if (status !== 201) throw new CliError(`could not ${mirror ? "mirror" : "import"} ${options.url} (HTTP ${status}): ${body?.message ?? "unknown error"}`, { code: "create_failed" });
  return { owner: s.username, repo: repoName, mirror, source: options.url, html_url: body.html_url };
}
export const runRepoSync = (options, io) => migrate(options, io, { mirror: true });
export const runRepoImport = (options, io) => migrate(options, io, { mirror: false });

/** `rit repo sync-now <owner/repo>`: triggers an immediate pull on an
 * existing mirror (`POST .../mirror-sync`) instead of waiting for the next
 * scheduled interval. */
export async function runRepoSyncNow(options, io) {
  const s = session(io, options, { required: true });
  const target = requireTarget(options, s.username);
  const { status, body } = await apiCall(io, s.apiUrl, repoPath(target.owner, target.repo, "/mirror-sync"), { method: "POST" }, s.token);
  if (status !== 200) throw new CliError(`could not sync ${target.owner}/${target.repo} now (HTTP ${status}): ${body?.message ?? "unknown error"}`, { code: "update_failed" });
  return { owner: target.owner, repo: target.repo, synced: true };
}
