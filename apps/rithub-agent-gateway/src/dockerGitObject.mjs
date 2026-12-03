// RIT-LEG: resolves one git object by its exact SHA directly from the
// engine's own object store, via `docker exec` into its app container --
// the same access path apps/rithub-code-search/src/grep.mjs and
// apps/rithub-security-presets/src/dockerGit.mjs already use (the
// `deploy` user cannot read the repo volume directly; it IS in the
// `docker` group). `git cat-file` resolves an object by sha regardless of
// whether any ref currently points to it -- which is exactly the case
// gitPackReader.mjs's REF_DELTA fallback needs: a thin pack can delta
// against an object that only exists server-side because an EARLIER push
// from this same agent-session landed in the object store under a
// `refs/pending/<id>` staging ref (apps/rithub-agent-gateway/bin/
// start.mjs's hold mechanism) rather than the branch this push targets --
// fetching "the current content at this branch" over REST (the first
// version of this file's approach) misses that case entirely, because the
// object was never reachable from any branch to begin with. Resolving by
// the delta's own base sha, straight from the object store, has no such
// blind spot.
import { execFile } from "node:child_process";

const CONTAINER = process.env.RITHUB_APP_CONTAINER || "rithub-server-app";
const REPO_ROOT = process.env.RITHUB_REPO_ROOT || "/data/git/repositories";

function gitDirFor(owner, repo) {
  return `${REPO_ROOT}/${owner.toLowerCase()}/${repo.toLowerCase()}.git`;
}

/** Returns `{ type, data }` for the object at `sha` in this repo's own
 * object store, or `null` if it genuinely doesn't exist anywhere (loose or
 * packed, reachable or not) -- `git cat-file`'s own "Not a valid object
 * name" exit is the only case treated as absence; any other failure
 * (timeout, docker/container trouble) throws, since that's a real
 * can't-verify situation, not a confirmed-absent one. */
function execGit(gitDir, args, { timeoutMs, encoding }) {
  return new Promise((resolve, reject) => {
    execFile(
      "docker",
      ["exec", "-u", "git", CONTAINER, "git", `--git-dir=${gitDir}`, ...args],
      { timeout: timeoutMs, maxBuffer: 8 * 1024 * 1024, encoding },
      (err, stdout, stderr) => {
        if (err) {
          if (/Not a valid object name|bad file|does not exist/i.test(String(stderr))) return resolve(null);
          if (err.killed) return reject(new Error(`docker exec ${args[0]} timed out`));
          return reject(new Error(stderr?.toString().slice(0, 300) || err.message));
        }
        resolve(stdout);
      }
    );
  });
}

export async function resolveObjectBySha(owner, repo, sha, { timeoutMs = 6000 } = {}) {
  const gitDir = gitDirFor(owner, repo);
  const typeOut = await execGit(gitDir, ["cat-file", "-t", sha], { timeoutMs, encoding: "utf8" });
  if (typeOut === null) return null;
  const type = typeOut.trim();
  // `cat-file <type> <sha>` (NOT `-p`) returns the exact RAW object bytes
  // -- load-bearing for tree objects specifically: `-p` pretty-prints a
  // tree as human-readable "<mode> <type> <sha>\t<name>" lines, which is
  // NOT the binary format gitPackReader.mjs's `parseTreeEntries` expects
  // (mode-space-name-NUL-20rawbytes, repeated). Using the real type here
  // keeps blob/tree/commit all byte-identical to what the packfile parser
  // already produces for the in-pack case, so callers never need to know
  // which path resolved an object.
  const data = await execGit(gitDir, ["cat-file", type, sha], { timeoutMs, encoding: "buffer" });
  if (data === null) return null;
  return { type, data };
}
