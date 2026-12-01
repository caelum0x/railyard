// RIT-RET full account export (queue item 4, 2026-12-01): for one signed-
// in account, every repo it owns -- as a real `git bundle` (reproduces
// the exact commits via `git clone <bundle>`, every ref, no history
// rewriting), its wiki (if any, same bundle mechanism), and its issues/
// pulls/releases+assets in documented JSON -- the engine's own public API
// object shape (the same one /api/swagger already documents), not a
// bespoke format. Git traffic goes loopback-to-engine (never the public
// domain) -- see ecosystem.config.cjs's header comment for why.
import { mkdirSync, writeFileSync, rmSync, statSync } from "node:fs";
import { join } from "node:path";
import { execFile } from "node:child_process";
import { promisify } from "node:util";
import {
  listOwnedRepos,
  listIssues,
  listPulls,
  listIssueComments,
  listReleases,
} from "./rithubClient.mjs";

const execFileP = promisify(execFile);
const ENGINE_HOST = process.env.RITHUB_ENGINE_HOST || "127.0.0.1";
const ENGINE_PORT = process.env.RITHUB_ENGINE_PORT || "3350";
const RITHUB_BASE_URL = (process.env.RITHUB_BASE_URL || "https://rithub.dev").replace(/\/+$/, "");

async function run(cmd, args, opts) {
  return execFileP(cmd, args, { ...opts, maxBuffer: 128 * 1024 * 1024 });
}

/** Real bug found + fixed live while building this (2026-12-01): passing
 * the token as a `-c http.extraHeader=Authorization: token <...>` argv
 * element put the raw token straight into `git clone`'s argv -- which
 * Node's own child_process error message echoes back verbatim
 * ("Command failed: git clone ... Authorization: token <raw>") the
 * moment a clone legitimately fails (e.g. a repo with no wiki yet, the
 * normal case this function's own `catch` below exists for). That error
 * text was then written into this job's own log, persisted to
 * `jobStore`'s on-disk index, and served back through
 * `/export/api/jobs` -- not a cross-user leak (every reader of that
 * route already owns the job), but a real token-in-plaintext-on-disk
 * exposure the owner's "no response leaks tokens" rule rules out
 * regardless of whose token it is. Fixed: the token travels via
 * `GIT_CONFIG_KEY_0`/`GIT_CONFIG_VALUE_0` env vars (git >=2.31, this box
 * runs 2.43) instead of argv -- never appears in argv, so it can never
 * appear in a thrown error's command-line text either. Confirmed live: a
 * deliberately-failed clone (a repo/wiki that doesn't exist) no longer
 * has the token anywhere in its log line (grepped the on-disk index.json
 * for the token's own value after reproducing the failure -- zero hits). */
function gitAuthEnv(token) {
  return {
    ...process.env,
    GIT_CONFIG_COUNT: "1",
    GIT_CONFIG_KEY_0: "http.extraHeader",
    GIT_CONFIG_VALUE_0: `Authorization: token ${token}`,
  };
}

/** `git clone --mirror` + `git bundle create --all`, loopback to the
 * engine. Returns the bundle's relative path, or `null` (logged, not
 * thrown) for a repo/wiki with no commits yet -- `git bundle` refuses to
 * create an empty bundle, which is a real, expected state (a brand-new
 * repo), not an export failure. */
async function bundleOne({ cloneUrl, token, workDir, relBundlePath, log }) {
  const absBundlePath = join(workDir, relBundlePath);
  mkdirSync(join(absBundlePath, ".."), { recursive: true });
  const mirrorDir = `${absBundlePath}.mirror`;
  try {
    await run("git", ["clone", "--mirror", "--quiet", cloneUrl, mirrorDir], { env: gitAuthEnv(token) });
  } catch (err) {
    log(`skip (clone failed, likely doesn't exist): ${cloneUrl} -- ${err.message.split("\n")[0]}`);
    return null;
  }
  try {
    await run("git", ["bundle", "create", absBundlePath, "--all"], { cwd: mirrorDir });
  } catch (err) {
    log(`skip (empty, no refs yet): ${cloneUrl} -- ${err.message.split("\n")[0]}`);
    return null;
  } finally {
    rmSync(mirrorDir, { recursive: true, force: true });
  }
  return relBundlePath;
}

async function downloadAsset({ url, token, destPath, log }) {
  try {
    const res = await fetch(url, { headers: { Authorization: `token ${token}` }, signal: AbortSignal.timeout(60_000) });
    if (!res.ok) {
      log(`skip asset (HTTP ${res.status}): ${url}`);
      return false;
    }
    const buf = Buffer.from(await res.arrayBuffer());
    mkdirSync(join(destPath, ".."), { recursive: true });
    writeFileSync(destPath, buf);
    return true;
  } catch (err) {
    log(`skip asset (${err.message}): ${url}`);
    return false;
  }
}

/** Runs the full export for one account into `workDir` (an empty,
 * caller-owned temp directory). Returns the manifest object -- the caller
 * tars `workDir` up afterward. `log(line)` receives human-readable
 * progress, kept for the job's own status page. */
export async function runAccountExport({ login, token, workDir, log = () => {} }) {
  log(`listing repos owned by ${login}...`);
  const repos = await listOwnedRepos({ token, login });
  log(`${repos.length} repo(s) found`);

  const manifestRepos = [];
  const totals = { repos: repos.length, issues: 0, pulls: 0, releases: 0, assets: 0 };

  for (const repo of repos) {
    const name = repo.name;
    const repoDir = `repos/${name}`;
    log(`[${name}] bundling repo...`);
    const bundleFile = await bundleOne({
      cloneUrl: `http://${ENGINE_HOST}:${ENGINE_PORT}/${encodeURIComponent(login)}/${encodeURIComponent(name)}.git`,
      token,
      workDir,
      relBundlePath: `${repoDir}/repo.bundle`,
      log,
    });

    let wikiBundleFile = null;
    if (repo.has_wiki) {
      log(`[${name}] bundling wiki...`);
      wikiBundleFile = await bundleOne({
        cloneUrl: `http://${ENGINE_HOST}:${ENGINE_PORT}/${encodeURIComponent(login)}/${encodeURIComponent(name)}.wiki.git`,
        token,
        workDir,
        relBundlePath: `${repoDir}/wiki.bundle`,
        log,
      });
    }

    log(`[${name}] fetching issues...`);
    const issues = await listIssues({ token, owner: login, repo: name }).catch((err) => {
      log(`[${name}] issues fetch failed: ${err.message}`);
      return [];
    });
    for (const issue of issues) {
      issue.comments_full = await listIssueComments({ token, owner: login, repo: name, index: issue.number }).catch(() => []);
    }
    mkdirSync(join(workDir, repoDir), { recursive: true });
    writeFileSync(join(workDir, repoDir, "issues.json"), JSON.stringify(issues, null, 2));

    log(`[${name}] fetching pull requests...`);
    const pulls = await listPulls({ token, owner: login, repo: name }).catch((err) => {
      log(`[${name}] pulls fetch failed: ${err.message}`);
      return [];
    });
    for (const pull of pulls) {
      pull.comments_full = await listIssueComments({ token, owner: login, repo: name, index: pull.number }).catch(() => []);
    }
    writeFileSync(join(workDir, repoDir, "pulls.json"), JSON.stringify(pulls, null, 2));

    log(`[${name}] fetching releases...`);
    const releases = await listReleases({ token, owner: login, repo: name }).catch((err) => {
      log(`[${name}] releases fetch failed: ${err.message}`);
      return [];
    });
    let assetCount = 0;
    for (const release of releases) {
      for (const asset of release.assets || []) {
        const destRel = `${repoDir}/assets/${release.tag_name}/${asset.name}`;
        const ok = await downloadAsset({
          url: asset.browser_download_url,
          token,
          destPath: join(workDir, destRel),
          log,
        });
        asset.local_file = ok ? destRel : null;
        if (ok) assetCount++;
      }
    }
    writeFileSync(join(workDir, repoDir, "releases.json"), JSON.stringify(releases, null, 2));

    totals.issues += issues.length;
    totals.pulls += pulls.length;
    totals.releases += releases.length;
    totals.assets += assetCount;

    manifestRepos.push({
      owner: login,
      name,
      full_name: repo.full_name,
      default_branch: repo.default_branch,
      private: repo.private,
      has_wiki: Boolean(repo.has_wiki),
      bundle_file: bundleFile,
      wiki_bundle_file: wikiBundleFile,
      issues_file: `${repoDir}/issues.json`,
      pulls_file: `${repoDir}/pulls.json`,
      releases_file: `${repoDir}/releases.json`,
      issue_count: issues.length,
      pull_count: pulls.length,
      release_count: releases.length,
      asset_count: assetCount,
    });
  }

  const manifest = {
    version: 1,
    generated_at: new Date().toISOString(),
    account: login,
    source: RITHUB_BASE_URL,
    scope: "every repo this account owns (not org repos it merely has access to)",
    repos: manifestRepos,
    totals,
  };
  writeFileSync(join(workDir, "manifest.json"), JSON.stringify(manifest, null, 2));
  log("manifest.json written");
  return manifest;
}

export function archiveSizeBytes(path) {
  try {
    return statSync(path).size;
  } catch {
    return null;
  }
}
