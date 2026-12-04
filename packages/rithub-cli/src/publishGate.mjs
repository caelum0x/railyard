// `rit publish gate` -- plans/railyard.md "IDEAS 2026-12-04" idea 3
// (score 2.08, "verify ai generated code before publishing npm package").
// Not a new publish mechanism -- a required pre-publish check a workflow
// (or a human, before running `npm publish`/`twine upload` by hand) runs
// first. Reuses 2 real signals already live in this codebase rather than
// inventing a new provenance format:
//   1. The commit's own `Co-Authored-By:` trailer -- every commit this
//      repo's own agents make already carries one (see this very repo's
//      git log). A commit with NO such trailer is human-authored and the
//      gate does not apply to it at all -- this is deliberately an
//      AI-authorship gate, not a generic pre-publish lint.
//   2. apps/rithub-evidence's existing per-commit evidence store (`rit
//      evidence report`/`rit evidence hook install`) -- an AI-authored
//      commit needs a PASSING (`exit_code === 0`) evidence entry on file
//      for that exact sha before this gate allows it through.
// Fails closed: no evidence, or the latest evidence entry failed, blocks
// with exit 1 and a reason naming the exact gap -- never a silent pass.
import { CliError } from "./init.mjs";
import { resolveRepoArg } from "./repo-arg.mjs";
import { apiCall } from "./http.mjs";

// Matches this repo's own real commit trailers (`Co-Authored-By: Claude
// Opus 5.5 <noreply@anthropic.com>`) and the common equivalents for other
// coding agents -- intentionally a short, named list rather than a vague
// "looks automated" heuristic, so a human reviewing a block message knows
// exactly which name tripped it.
const AI_AGENT_NAMES = ["claude", "gpt", "codex", "copilot", "cursor", "gemini", "devin", "aider", "cline"];
const AI_CO_AUTHOR_RE = new RegExp(`Co-Authored-By:[^\\n]*\\b(${AI_AGENT_NAMES.join("|")})\\b`, "i");

function currentCommitSha(io, cwd) {
  const res = io.run("git", ["rev-parse", "HEAD"], cwd);
  return res.ok ? res.output.trim() : null;
}

function commitMessageBody(io, cwd, sha) {
  const res = io.run("git", ["show", "-s", "--format=%B", sha], cwd);
  return res.ok ? res.output : "";
}

function evidencePath(r, sha) {
  return `/evidence/api/${encodeURIComponent(r.owner)}/${encodeURIComponent(r.repo)}/commits/${encodeURIComponent(sha)}`;
}

/**
 * Returns `{ allowed, sha, agent?, reason }`. `allowed === false` is the
 * one case a caller (a CI step, a `publish` npm script, a human) should
 * treat as "stop, do not publish" -- the CLI wrapper below turns that
 * into a non-zero exit code.
 */
export async function runPublishGateCheck(options, io) {
  const r = resolveRepoArg(io, options);
  const sha = options.sha || currentCommitSha(io, options.cwd);
  if (!sha) throw new CliError("could not resolve the current commit (`git rev-parse HEAD` failed) -- pass --sha <sha>", { code: "no_repo" });

  const message = commitMessageBody(io, options.cwd, sha);
  const match = AI_CO_AUTHOR_RE.exec(message);
  if (!match) {
    return { allowed: true, sha, reason: "human-authored commit (no AI co-author trailer) -- this gate only applies to AI-authored commits" };
  }
  const agent = match[1];

  const { status, body } = await apiCall(io, r.apiUrl, evidencePath(r, sha), { method: "GET" }, r.session?.token);
  if (status !== 200) {
    return { allowed: false, sha, agent, reason: `could not read evidence for this commit (HTTP ${status}) -- cannot verify, blocking rather than guessing` };
  }
  const entries = body?.evidence ?? [];
  if (!entries.length) {
    return {
      allowed: false,
      sha,
      agent,
      reason: `this commit has an AI co-author (${agent}) and no evidence report on file -- run \`rit evidence report -- <test command>\` (or \`rit evidence hook install\` once, or a CI workflow step) before publishing`,
    };
  }
  // Insertion order from the store (oldest first, see apps/rithub-evidence/
  // src/store.mjs's plain `.push()`) -- the LAST entry is the most recent.
  const latest = entries[entries.length - 1];
  if (latest.exit_code !== 0) {
    return {
      allowed: false,
      sha,
      agent,
      reason: `this commit has an AI co-author (${agent}) and its latest evidence report failed (exit ${latest.exit_code}: \`${latest.command}\`) -- fix it and report again before publishing`,
    };
  }
  return {
    allowed: true,
    sha,
    agent,
    reason: `AI co-author (${agent}) verified via a passing evidence report (exit 0: \`${latest.command}\`, reported by ${latest.reported_by ?? "unknown"})`,
  };
}
