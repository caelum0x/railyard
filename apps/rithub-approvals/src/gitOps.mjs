// The actual git-level mechanics of "land a held push" / "throw a held
// push away", using git itself (via child_process), never a second,
// bespoke ref-update implementation. This is the one structural idea the
// whole feature is built on (see plans/rithub-docs/architecture/
// 00-overview.md §4): a push that needs approval already landed its
// objects on the server the moment `rit push` ran, just on an
// unprotected staging ref (`refs/pending/<id>`) instead of the real
// target branch. Approving is a second, ordinary git push -- from that
// staging ref onto the target ref -- authenticated with the approving
// human's own token (so the landing push can never do more than that
// human's own Rithub permissions already allow); denying is a push that
// deletes the staging ref and touches nothing else. No admin/service
// credential is stored or used anywhere in this file.
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

function run(args, cwd) {
  try {
    const out = execFileSync("git", args, {
      cwd,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
      env: { ...process.env, GIT_TERMINAL_PROMPT: "0" },
      timeout: 30_000,
    });
    return { ok: true, out };
  } catch (err) {
    return { ok: false, out: `${err.stdout ?? ""}${err.stderr ?? err.message ?? ""}` };
  }
}

/** Same one-shot, never-persisted auth pattern as the CLI's own
 * gitAuthedArgs (packages/rithub-cli/src/repo.mjs) -- the token rides on
 * `http.extraHeader` for this single invocation only. */
function authedArgs(token, args) {
  return ["-c", "credential.helper=", "-c", `http.extraHeader=Authorization: token ${token}`, ...args];
}

function withScratch(prefix, fn) {
  const scratch = mkdtempSync(join(tmpdir(), prefix));
  try {
    const init = run(["init", "--bare", scratch]);
    if (!init.ok) throw new Error(`git init --bare failed: ${init.out}`);
    return fn(scratch);
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
}

/** Approve: fetch the staged objects off `pendingRef`, push them onto
 * `targetRef` (force only if the approval itself was a force-push/delete
 * action), then clean up the staging ref. Throws on any git failure --
 * callers must not mark an approval "approved" unless this actually
 * lands, since that is the one real safety property the whole feature
 * exists for. */
export function landPendingPush({ baseUrl, owner, repo, pendingRef, targetRef, force, token }) {
  const url = `${baseUrl.replace(/\/$/, "")}/${owner}/${repo}.git`;
  return withScratch("rit-approve-", (scratch) => {
    const fetchR = run(authedArgs(token, ["fetch", url, pendingRef]), scratch);
    if (!fetchR.ok) throw new Error(`could not fetch the held push's objects: ${fetchR.out.slice(-600)}`);
    const pushArgs = ["push", ...(force ? ["--force"] : []), url, `FETCH_HEAD:${targetRef}`];
    const pushR = run(authedArgs(token, pushArgs), scratch);
    if (!pushR.ok) throw new Error(`landing push failed (not a fast-forward? re-check and re-approve): ${pushR.out.slice(-600)}`);
    // Best-effort cleanup -- a leftover refs/pending/<id> ref is inert (not
    // reachable from any branch) and never blocks a future approval.
    run(authedArgs(token, ["push", url, `:${pendingRef}`]), scratch);
    return { ok: true, log: pushR.out };
  });
}

/** Deny: delete the staging ref. The target branch was never touched, so
 * there is nothing else to undo. */
export function discardPendingRef({ baseUrl, owner, repo, pendingRef, token }) {
  const url = `${baseUrl.replace(/\/$/, "")}/${owner}/${repo}.git`;
  return withScratch("rit-deny-", (scratch) => {
    const delR = run(authedArgs(token, ["push", url, `:${pendingRef}`]), scratch);
    // A staging ref that never actually landed (CLI push step failed before
    // confirm) legitimately 404s here -- not a reason to fail the deny.
    return { ok: true, log: delR.out };
  });
}

/** Resolves a branch's current tip on the real remote, or the all-zero SHA
 * if the branch doesn't exist yet (new-branch case) -- used to record a
 * real `oldrev` on the approval record, the same field git's own
 * pre-receive hook would see. */
export function remoteBranchTip({ baseUrl, owner, repo, branch, token }) {
  const url = `${baseUrl.replace(/\/$/, "")}/${owner}/${repo}.git`;
  const r = run(authedArgs(token, ["ls-remote", url, `refs/heads/${branch}`]));
  if (!r.ok) return null;
  const sha = r.out.split(/\s+/)[0];
  return sha || "0000000000000000000000000000000000000000";
}

/** Confirms the staged ref really landed with the exact SHA the CLI
 * reported, before flipping an approval to "pending" -- defense against a
 * client reporting a newrev it never actually pushed. */
export function remotePendingTip({ baseUrl, owner, repo, pendingRef, token }) {
  const url = `${baseUrl.replace(/\/$/, "")}/${owner}/${repo}.git`;
  const r = run(authedArgs(token, ["ls-remote", url, pendingRef]));
  if (!r.ok) return null;
  return r.out.split(/\s+/)[0] || null;
}
