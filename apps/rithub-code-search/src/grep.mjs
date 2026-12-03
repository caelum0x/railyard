// Runs `git grep` on a bare repo inside the app container (the `deploy` user
// cannot read the repo volume directly; `docker exec` is the same access path
// rithub-limits already uses for Postgres). Arguments go through execFile as
// an array, never a shell, and the query is passed after `-e` so it can never
// be read as an option. Fixed-string, case-insensitive, binary files skipped.

import { execFile } from "node:child_process";

const CONTAINER = process.env.RITHUB_APP_CONTAINER || "rithub-server-app";
const REPO_ROOT = process.env.RITHUB_REPO_ROOT || "/data/git/repositories";
const LINE_RE = /^HEAD:(.+?):(\d+):(.*)$/;
const MAX_LINE = 300;

/**
 * @returns {Promise<Array<{path:string, line:number, text:string}>>}
 */
export function grepRepo(owner, repo, query, { perFile = 3, maxHits = 50, timeoutMs = 6000 } = {}) {
  const gitDir = `${REPO_ROOT}/${owner.toLowerCase()}/${repo.toLowerCase()}.git`;
  const args = [
    "exec", "-u", "git", CONTAINER,
    "git", `--git-dir=${gitDir}`, "grep", "-I", "-n", "-i", "-F", `--max-count=${perFile}`, "-e", query, "HEAD", "--",
  ];
  return new Promise((resolve, reject) => {
    execFile("docker", args, { timeout: timeoutMs, maxBuffer: 2 * 1024 * 1024 }, (err, stdout) => {
      // git grep exits 1 for "no matches"; anything else with no output is a real error.
      if (err && !(err.code === 1 && !stdout)) {
        if (err.code === 1) return resolve([]);
        if (err.killed) return reject(new Error("search timed out"));
        if (/does not have any commits|bad revision|unknown revision|not a git repository/i.test(String(err.message))) return resolve([]);
        return reject(new Error("search failed"));
      }
      const hits = [];
      for (const raw of stdout.split("\n")) {
        const m = LINE_RE.exec(raw);
        if (!m) continue;
        hits.push({ path: m[1], line: Number(m[2]), text: m[3].length > MAX_LINE ? `${m[3].slice(0, MAX_LINE)}…` : m[3] });
        if (hits.length >= maxHits) break;
      }
      resolve(hits);
    });
  });
}
