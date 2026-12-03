// RIT-BRD: the exact same access path apps/rithub-code-search/src/grep.mjs
// already uses and documents -- the `deploy` user running this pm2
// process cannot read the engine's repo volume directly (root-owned
// Docker volume), but IS in the `docker` group, so `docker exec` into the
// engine's own app container is the one real way to read repo content.
// Arguments always go through execFile as an array, never a shell string.
import { execFile } from "node:child_process";

const CONTAINER = process.env.RITHUB_APP_CONTAINER || "rithub-server-app";
const REPO_ROOT = process.env.RITHUB_REPO_ROOT || "/data/git/repositories";

function gitDirFor(owner, repo) {
  return `${REPO_ROOT}/${owner.toLowerCase()}/${repo.toLowerCase()}.git`;
}

/** Reads one file's content at `ref` (defaults to `HEAD`, the repo's
 * default branch -- but the caller is usually checking the SPECIFIC
 * branch that was just pushed, which is not always the default branch,
 * e.g. a repo's very first push often lands on a feature branch before
 * anything is ever on `main`). Returns `null` if the file doesn't exist
 * at that ref (git's own exit code 128 for a bad path), never throws for
 * that case. */
export function readFileAtHead(owner, repo, path, { ref = "HEAD", timeoutMs = 6000 } = {}) {
  const gitDir = gitDirFor(owner, repo);
  const args = ["exec", "-u", "git", CONTAINER, "git", `--git-dir=${gitDir}`, "show", `${ref}:${path}`];
  return new Promise((resolve, reject) => {
    execFile("docker", args, { timeout: timeoutMs, maxBuffer: 4 * 1024 * 1024 }, (err, stdout, stderr) => {
      if (err) {
        if (err.killed) return reject(new Error("docker exec timed out"));
        // git show exits non-zero for "path does not exist at that revision"
        // (fatal: path '...' does not exist) -- treated as absence, not error.
        if (/does not exist|Not a valid object name|unknown revision/i.test(String(stderr))) return resolve(null);
        return reject(new Error(stderr?.toString().slice(0, 300) || err.message));
      }
      resolve(stdout);
    });
  });
}

/** Multi-word OR grep across the whole tree at HEAD, restricted to a few
 * path hints (directory/extension substrings) when given, same
 * `--all-match`-free OR semantics as grep.mjs's non-`--all-match` path
 * (any one of `patterns` on a line is a hit). Returns matched `{path,
 * line, text}` entries, capped. */
export function grepAnyAtHead(owner, repo, patterns, { pathHints = [], maxHits = 20, timeoutMs = 8000, ref = "HEAD" } = {}) {
  const gitDir = gitDirFor(owner, repo);
  const patternArgs = patterns.flatMap((p) => ["-e", p]);
  const pathspecs = pathHints.length ? pathHints.map((h) => `*${h}*`) : [];
  const args = [
    "exec", "-u", "git", CONTAINER,
    "git", `--git-dir=${gitDir}`, "grep", "-I", "-n", "-i", "-E",
    `--max-count=${maxHits}`,
    ...patternArgs,
    ref, "--", ...pathspecs,
  ];
  return new Promise((resolve, reject) => {
    execFile("docker", args, { timeout: timeoutMs, maxBuffer: 2 * 1024 * 1024 }, (err, stdout) => {
      if (err) {
        if (err.code === 1) return resolve([]); // no matches
        if (err.killed) return reject(new Error("grep timed out"));
        return reject(new Error(err.message));
      }
      const lines = stdout.toString("utf8").split("\n").filter(Boolean).slice(0, maxHits);
      const out = [];
      // git grep's output prefixes every line with the ref it searched
      // (e.g. `feature-preset-test:path:line:text`), not always literally
      // `HEAD:` -- this must track the real `ref` the call used above, or
      // every hit on a non-HEAD ref silently fails to parse and comes
      // back as zero findings (exactly the live bug this fixes, caught
      // 2026-12-04 testing RIT-BRD against a real feature-branch push).
      const refPattern = ref.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
      const lineRe = new RegExp(`^${refPattern}:(.+?):(\\d+):(.*)$`);
      for (const line of lines) {
        const m = lineRe.exec(line);
        if (m) out.push({ path: m[1], line: Number(m[2]), text: m[3].slice(0, 200) });
      }
      resolve(out);
    });
  });
}
