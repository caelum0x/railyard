// The actual feature: for every one of a signed-in user's own Rithub
// repos that was imported from GitHub (has a recorded `original_url`),
// add a real engine-side push-mirror pointing back at that same GitHub repo --
// a native engine feature (confirmed live against this build's own
// swagger, 2026-11-30: POST /repos/{owner}/{repo}/push_mirrors), just
// never wired into a one-click product flow before.
//
// Every repo already imported through Rithub's existing bulk-import path
// is already an engine-side *pull* mirror (bulk-migrate.sh's migrate call sets
// `mirror: true, mirror_interval: '8h'`), so GitHub -> Rithub sync already
// exists. What's missing -- what this adds -- is the other direction:
// Rithub -> GitHub, so a push made straight to Rithub during a GitHub
// outage or account lockout lands back on GitHub once GitHub is reachable
// again. the engine syncs a push mirror on every push to the local repo (when
// sync_on_commit is set) and retries on its own interval on failure, so a
// push made while GitHub is down is not lost -- it is retried until it
// lands, with no further action from the user.

import { listOwnRepos, listPushMirrors, createPushMirror, RithubAdminError } from "./rithubAdmin.mjs";

const GITHUB_ORIGIN_RE = /^(?:https?:\/\/|git@)github\.com[/:]([^/]+)\/(.+?)(?:\.git)?$/i;

function parseGithubOriginalUrl(originalUrl) {
  if (!originalUrl) return null;
  const match = GITHUB_ORIGIN_RE.exec(originalUrl.trim());
  if (!match) return null;
  const [, owner, repo] = match;
  return { owner, repo, cloneUrl: `https://github.com/${owner}/${repo}.git` };
}

function alreadyMirrorsTo(existingMirrors, cloneUrl) {
  const target = cloneUrl.toLowerCase();
  return existingMirrors.some((m) => (m.remote_address || "").toLowerCase().replace(/\.git$/, "") === target.replace(/\.git$/, ""));
}

/**
 * @returns {Promise<{totalRepos: number, githubImported: number, protected: number, alreadyProtected: number, errors: number, repos: Array}>}
 */
export async function enableProtectionForUser({ admin, login, githubToken }) {
  const repos = await listOwnRepos(admin, login);
  const results = [];
  let protectedCount = 0;
  let alreadyCount = 0;
  let errorCount = 0;
  let githubImported = 0;

  for (const repo of repos) {
    const parsed = parseGithubOriginalUrl(repo.original_url);
    if (!parsed) continue; // not a GitHub import (native repo, or imported from elsewhere) -- nothing to protect.
    githubImported += 1;

    try {
      const existing = await listPushMirrors(admin, login, repo.name);
      if (alreadyMirrorsTo(existing, parsed.cloneUrl)) {
        alreadyCount += 1;
        const mirror = existing.find((m) => (m.remote_address || "").toLowerCase().includes(parsed.repo.toLowerCase()));
        results.push({ name: repo.name, status: "already_protected", lastError: mirror?.last_error || null, lastUpdate: mirror?.last_update || null });
        continue;
      }

      if (!githubToken) {
        results.push({ name: repo.name, status: "needs_github_token", target: parsed.cloneUrl });
        continue;
      }

      await createPushMirror(admin, login, repo.name, {
        remoteAddress: parsed.cloneUrl,
        remoteUsername: "x-access-token",
        remotePassword: githubToken,
        interval: "10m0s",
        syncOnCommit: true,
      });
      protectedCount += 1;
      results.push({ name: repo.name, status: "protected", target: parsed.cloneUrl });
    } catch (err) {
      errorCount += 1;
      const message = err instanceof RithubAdminError ? `${err.status}: ${err.message}` : String(err?.message || err);
      results.push({ name: repo.name, status: "error", error: message });
    }
  }

  return {
    totalRepos: repos.length,
    githubImported,
    protected: protectedCount,
    alreadyProtected: alreadyCount,
    errors: errorCount,
    repos: results,
  };
}
