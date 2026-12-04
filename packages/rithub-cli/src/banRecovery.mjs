// `rit recover-github <directory>` -- plans/railyard.md "IDEAS
// 2026-12-04" idea 6 (score 1.78, "github suspended my account no
// reason"). Real-world check done before writing this (2026-12-04, live
// against caelum0x's own real-world flagged/hidden GitHub account, see
// plans/railyard.md "Open blockers"): GitHub fully locks out a suspended
// account's repos from BOTH its REST API (`GET /users/<u>/repos` ->
// `200 []`, not the real list) AND plain anonymous git clone (`401` on
// `info/refs`) -- so a server-side "import from this GitHub URL" feature
// (the existing `rit repo import <url>`) cannot help at all; GitHub
// itself refuses to hand the data over to anyone, suspended owner or not.
//
// The one thing a suspended user still reliably has: their own LOCAL
// clones already on disk. This walks a directory tree, finds every real
// git repo in it (recognized by a `.git` directory, any remote or none --
// local-only work is just as worth recovering), and `git push --mirror`s
// each one straight from local disk into a freshly created Rithub repo --
// no GitHub access of any kind required, because none of the actual repo
// data ever has to come from GitHub again.
import { readdirSync, statSync, existsSync } from "node:fs";
import { join, basename } from "node:path";
import { CliError } from "./init.mjs";
import { resolveSession } from "./config.mjs";
import { apiCall } from "./http.mjs";
import { gitAuthedArgs } from "./repo.mjs";

const NAME_RE = /^[A-Za-z0-9._-]{1,100}$/;
const IGNORED_DIR_NAMES = new Set(["node_modules", ".git", "dist", "build", ".next", "coverage"]);

function sanitizeRepoName(name) {
  const cleaned = String(name || "").replace(/[^A-Za-z0-9._-]/g, "-").replace(/^-+|-+$/g, "");
  return NAME_RE.test(cleaned) ? cleaned : null;
}

/** Finds every git repo under `root`, depth-bounded (a suspended user's
 * "all my projects" directory is rarely more than a few levels deep, and
 * an unbounded walk into something like `~` could take forever / wander
 * into unrelated huge trees). A directory that IS a git repo is not
 * descended into further (nested repos, e.g. git submodules checked out
 * as plain clones, are reported but not double-counted via their
 * parent's walk). */
function findGitRepos(root, { maxDepth = 4 } = {}) {
  const found = [];
  function walk(dir, depth) {
    if (depth > maxDepth) return;
    if (existsSync(join(dir, ".git"))) {
      found.push(dir);
      return; // do not descend into a repo looking for nested repos
    }
    let entries;
    try {
      entries = readdirSync(dir, { withFileTypes: true });
    } catch {
      return; // unreadable dir (permissions) -- skip, not fatal
    }
    for (const entry of entries) {
      if (!entry.isDirectory() || entry.name.startsWith(".") || IGNORED_DIR_NAMES.has(entry.name)) continue;
      walk(join(dir, entry.name), depth + 1);
    }
  }
  walk(root, 0);
  return found;
}

function originUrl(io, repoPath) {
  const res = io.run("git", ["remote", "get-url", "origin"], repoPath);
  return res.ok ? res.output.trim() : null;
}

/**
 * The wizard itself: scan, then for each found repo, create-if-missing +
 * mirror-push. Returns a per-repo result array plus totals, never throws
 * for one repo's failure (one bad repo must not abort the whole batch --
 * the exact situation this exists for is "I have 40 repos and need them
 * all safe NOW", not "stop at the first problem").
 */
export async function runBanRecovery(options, io) {
  const session = resolveSession(io, { apiUrl: options.apiUrl });
  if (!session) throw new CliError("not logged in -- run `rit login` first", { code: "not_logged_in" });
  const root = options.directory;
  if (!root) throw new CliError("`rit recover-github` needs a directory to scan: `rit recover-github <directory>`", { code: "invalid_argument" });
  let rootStat;
  try {
    rootStat = statSync(root);
  } catch {
    throw new CliError(`${root} does not exist or is not readable`, { code: "invalid_argument" });
  }
  if (!rootStat.isDirectory()) throw new CliError(`${root} is not a directory`, { code: "invalid_argument" });

  const repoPaths = findGitRepos(root, { maxDepth: options.maxDepth ?? 4 });
  const results = [];
  for (const repoPath of repoPaths) {
    const name = sanitizeRepoName(basename(repoPath));
    const origin = originUrl(io, repoPath);
    if (!name) {
      results.push({ path: repoPath, name: null, origin, status: "skipped", reason: "directory name is not a usable repo name" });
      continue;
    }
    try {
      const lookup = await apiCall(io, session.apiUrl, `/api/v1/repos/${encodeURIComponent(session.username)}/${encodeURIComponent(name)}`, { method: "GET" }, session.token);
      let repoInfo = lookup.body;
      if (lookup.status === 404) {
        const created = await apiCall(
          io,
          session.apiUrl,
          "/api/v1/user/repos",
          { method: "POST", body: JSON.stringify({ name, private: !!options.private, auto_init: false, description: origin ? `Recovered from a local clone (was: ${origin})` : "Recovered from a local clone" }) },
          session.token
        );
        if (created.status !== 201) {
          results.push({ path: repoPath, name, origin, status: "failed", reason: `could not create on Rithub (HTTP ${created.status}): ${created.body?.message ?? "unknown error"}` });
          continue;
        }
        repoInfo = created.body;
      } else if (lookup.status !== 200) {
        results.push({ path: repoPath, name, origin, status: "failed", reason: `could not look up on Rithub (HTTP ${lookup.status})` });
        continue;
      }

      const pushArgs = gitAuthedArgs(session.token, ["push", "--mirror", repoInfo.clone_url]);
      const pushResult = io.run("git", pushArgs, repoPath);
      if (!pushResult.ok) {
        results.push({ path: repoPath, name, origin, status: "failed", reason: `mirror push failed: ${pushResult.output.slice(-400)}` });
        continue;
      }
      results.push({ path: repoPath, name, origin, status: lookup.status === 404 ? "created" : "updated", html_url: repoInfo.html_url });
    } catch (err) {
      results.push({ path: repoPath, name, origin, status: "failed", reason: err.message });
    }
  }

  const totals = results.reduce(
    (acc, r) => {
      acc[r.status] = (acc[r.status] || 0) + 1;
      return acc;
    },
    {}
  );
  return { scanned: repoPaths.length, results, totals };
}
