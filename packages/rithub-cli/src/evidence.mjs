// `rit evidence report|list` -- the CLI half of the PR evidence store
// (apps/rithub-evidence, LEADER-RITHUB Horizon-2 "changes" service, v1
// slice). `report` runs a real command, captures its real exit code,
// duration, and output, and posts it against the current commit (or
// `--sha`); `list` reads evidence back for a commit or a pull number. The
// one-line curl in apps/rithub-evidence/README.md does the same POST for
// a caller that doesn't want the CLI.
import { spawnSync } from "node:child_process";
import { CliError } from "./init.mjs";
import { resolveRepoArg, requireSession } from "./repo-arg.mjs";
import { apiCall } from "./http.mjs";

function evidencePath(r, suffix) {
  return `/evidence/api/${encodeURIComponent(r.owner)}/${encodeURIComponent(r.repo)}${suffix}`;
}

function currentCommitSha(io, cwd) {
  const res = io.run("git", ["rev-parse", "HEAD"], cwd);
  if (!res.ok) return null;
  return res.output.trim();
}

/** Runs `commandArgs` (already split on the CLI's `--` separator) to
 * completion, combining stdout+stderr (interleaving isn't exact -- two
 * separate pipes read after the process exits -- but every byte either
 * stream wrote is captured, which is what the evidence store needs).
 * Never throws for a failing command; a non-zero/failed exit is itself
 * real evidence, not a CLI error. Only a command that could not be
 * spawned at all (not found, not executable) raises a `CliError`. */
function runCommand(commandArgs, cwd) {
  const [cmd, ...args] = commandArgs;
  const startedAt = Date.now();
  const result = spawnSync(cmd, args, { cwd, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"], shell: false });
  const durationMs = Date.now() - startedAt;
  if (result.error) {
    throw new CliError(`could not run \`${commandArgs.join(" ")}\`: ${result.error.message}`, { code: "spawn_failed" });
  }
  const exitCode = result.status !== null && result.status !== undefined ? result.status : 124; // 124: killed by signal, no numeric exit (same convention as `timeout(1)`)
  const output = `${result.stdout ?? ""}${result.stderr ?? ""}`;
  return { exitCode, durationMs, output };
}

/** `rit evidence report [--sha <sha>] [--repo <owner/name>] -- <command> [args...]` */
export async function runEvidenceReport(options, io) {
  const r = resolveRepoArg(io, options);
  requireSession(r);
  if (!options.commandArgs?.length) {
    throw new CliError("`rit evidence report` needs a command: `rit evidence report -- <command> [args...]`", { code: "invalid_argument" });
  }
  const sha = options.sha || currentCommitSha(io, options.cwd);
  if (!sha) throw new CliError("could not resolve the current commit (`git rev-parse HEAD` failed) -- pass --sha <sha>", { code: "no_repo" });

  const { exitCode, durationMs, output } = runCommand(options.commandArgs, options.cwd);
  const { status, body } = await apiCall(
    io,
    r.apiUrl,
    evidencePath(r, `/commits/${encodeURIComponent(sha)}`),
    { method: "POST", body: JSON.stringify({ command: options.commandArgs.join(" "), exit_code: exitCode, duration_ms: durationMs, output }) },
    r.session.token
  );
  if (status !== 201) throw new CliError(`could not post evidence (HTTP ${status}): ${body?.error ?? body?.message ?? "unknown error"}`, { code: "post_failed" });
  return {
    owner: r.owner,
    repo: r.repo,
    sha,
    exit_code: body.exit_code,
    duration_ms: body.duration_ms,
    output_truncated: body.output_truncated,
    redacted_count: body.redacted_count,
    html_url: `${r.apiUrl}/${r.owner}/${r.repo}/commit/${sha}`,
  };
}

/** `rit evidence list [--sha <sha>|--pull <number>] [--repo <owner/name>]` */
export async function runEvidenceList(options, io) {
  const r = resolveRepoArg(io, options);
  let path;
  if (options.pull) {
    path = evidencePath(r, `/pulls/${encodeURIComponent(options.pull)}`);
  } else {
    const sha = options.sha || currentCommitSha(io, options.cwd);
    if (!sha) throw new CliError("pass --sha <sha> or --pull <number>, or run inside a git checkout.", { code: "invalid_argument" });
    path = evidencePath(r, `/commits/${encodeURIComponent(sha)}`);
  }
  const { status, body } = await apiCall(io, r.apiUrl, path, { method: "GET" }, r.session?.token);
  if (status !== 200) throw new CliError(`could not list evidence (HTTP ${status}): ${body?.error ?? "unknown error"}`, { code: "not_found" });
  return { owner: r.owner, repo: r.repo, ...body };
}
