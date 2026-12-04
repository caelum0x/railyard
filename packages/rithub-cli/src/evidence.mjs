// `rit evidence report|list|hook` -- the CLI half of the PR evidence store
// (apps/rithub-evidence, LEADER-RITHUB Horizon-2 "changes" service, v1
// slice). `report` runs a real command, captures its real exit code,
// duration, and output, and posts it against the current commit (or
// `--sha`); `list` reads evidence back for a commit or a pull number. The
// one-line curl in apps/rithub-evidence/README.md does the same POST for
// a caller that doesn't want the CLI.
//
// `hook install|uninstall|run` (2026-12-03) is the automatic half: nothing
// posted evidence by itself before this -- every entry was a human/agent
// running `report` or the curl by hand. `hook install` writes a git
// pre-push hook that runs this repo's configured command on every real
// `git push` and posts the real result with no further step, tagged
// `source: "hook"` so the Changes panel can say so. `hook run` is what
// that installed script actually calls; it is not meant to be typed by a
// person, though nothing stops it.
import { spawnSync } from "node:child_process";
import { CliError } from "./init.mjs";
import { resolveRepoArg, requireSession } from "./repo-arg.mjs";
import { resolveSession } from "./config.mjs";
import { apiCall } from "./http.mjs";

const HOOK_MARKER = "rit-evidence-pre-push-hook";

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

/** Same as `runCommand`, but takes one free-form shell string (what's
 * stored in `git config rithub.evidenceCommand`, e.g. `npm test -- --ci`)
 * instead of a pre-split argv -- `hook install` lets a person type a
 * normal shell command, so running it needs a real shell, not naive
 * whitespace splitting that would mangle quoted arguments. */
function runShellCommand(command, cwd) {
  const startedAt = Date.now();
  const result = spawnSync(command, { cwd, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"], shell: true });
  const durationMs = Date.now() - startedAt;
  if (result.error) {
    throw new CliError(`could not run \`${command}\`: ${result.error.message}`, { code: "spawn_failed" });
  }
  const exitCode = result.status !== null && result.status !== undefined ? result.status : 124;
  const output = `${result.stdout ?? ""}${result.stderr ?? ""}`;
  return { exitCode, durationMs, output };
}

/** `rit evidence report [--sha <sha>] [--repo <owner/name>] [--source <s>] -- <command> [args...]` */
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
    // `source` defaults server-side to "manual" for any caller that omits
    // it (every caller before 2026-12-03) -- only `hook run` below and a
    // caller that explicitly passes `--source actions` (for a workflow
    // step on the engine's own Actions runner; see
    // apps/rithub-evidence/README.md -- not yet proven end to end in this
    // pass, documented honestly as unproven) ever send anything else.
    { method: "POST", body: JSON.stringify({ command: options.commandArgs.join(" "), exit_code: exitCode, duration_ms: durationMs, output, ...(options.source ? { source: options.source } : {}) }) },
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

// ---------------------------------------------------------------------
// `rit evidence hook install|uninstall|run`
// ---------------------------------------------------------------------

/** Auto-detects a reasonable test/CI command from what's actually in the
 * repo root, so `rit evidence hook install` with no flags works for the
 * common case. Deliberately conservative: a stock, never-filled-in
 * `package.json` "test" script (npm's own default placeholder) is treated
 * as "no real command", not as `npm test` -- posting evidence that a
 * placeholder script "passed" every push would be worse than no evidence
 * at all. Returns `null` (never guesses) when nothing recognizable is
 * found; the caller must then pass `--command` explicitly. */
function detectTestCommand(io, cwd) {
  if (io.exists(`${cwd}/package.json`)) {
    try {
      const pkg = JSON.parse(io.readFile(`${cwd}/package.json`));
      const script = typeof pkg?.scripts?.test === "string" ? pkg.scripts.test : null;
      if (script && !/^echo\b.*no test specified/i.test(script.trim())) return "npm test";
    } catch {
      // unreadable/invalid package.json -- fall through to the other checks
    }
  }
  if (io.exists(`${cwd}/Cargo.toml`)) return "cargo test";
  if (io.exists(`${cwd}/go.mod`)) return "go test ./...";
  if (io.exists(`${cwd}/pyproject.toml`) || io.exists(`${cwd}/requirements.txt`) || io.exists(`${cwd}/setup.py`)) return "pytest";
  return null;
}

function repoRoot(io, cwd) {
  const res = io.run("git", ["rev-parse", "--show-toplevel"], cwd);
  if (!res.ok) throw new CliError("not inside a git checkout -- run this inside one.", { code: "no_repo" });
  return res.output.trim();
}

/** Resolves the real hooks directory for this checkout, respecting
 * `core.hooksPath` if the repo configures one (relative paths resolve
 * against the work tree root, same as git itself does) instead of always
 * assuming `.git/hooks` -- a checkout using a shared/custom hooks
 * directory (common for monorepos) must still get the hook in the place
 * git will actually run it from. */
function hooksDir(io, cwd) {
  const root = repoRoot(io, cwd);
  const configured = io.run("git", ["config", "--get", "core.hooksPath"], cwd);
  if (configured.ok && configured.output.trim()) {
    const p = configured.output.trim();
    return p.startsWith("/") ? p : `${root}/${p}`;
  }
  const gitDirRes = io.run("git", ["rev-parse", "--absolute-git-dir"], cwd);
  if (!gitDirRes.ok) throw new CliError("could not resolve this repo's .git directory.", { code: "no_repo" });
  return `${gitDirRes.output.trim()}/hooks`;
}

function hookScriptBody() {
  return `#!/bin/sh
# ${HOOK_MARKER} -- installed by \`rit evidence hook install\`. DO NOT EDIT
# BY HAND; re-run that command (optionally with a new --command) to
# change the configured test command, or run
# \`rit evidence hook uninstall\` to remove it.
#
# On every real \`git push\`, runs this repo's configured command
# (\`git config rithub.evidenceCommand\`) against the commit actually
# being pushed and posts its real exit code/duration/output to Rithub as
# evidence (source: hook) -- no human step, no CI service needed. See
# apps/rithub-evidence and packages/rithub-cli/src/evidence.mjs.
#
# 2026-12-04: also runs \`rit agents check\` (plans/railyard.md idea 4) and
# \`rit publish gate\` (idea 3) and prints a one-line warning to stderr if
# either flags something -- AGENTS.md drifted from the real repo, or this
# commit has an AI co-author with no passing evidence yet. Deliberately
# informational only, same as the evidence step itself: this hook's whole
# job is reporting facts about a push, never deciding whether it lands.
# The publish-gate check runs AFTER the evidence post above, so a commit
# whose configured test command just passed is already gate-ready by the
# time that check runs -- no separate step required for the common case.
#
# Never blocks the push on its own account: whatever any of these 3
# steps does or fails to do (not logged in, command fails, network error)
# always exits 0 from its own side. If a pre-push hook already existed
# when this one was installed, it was preserved as
# pre-push.before-rit-evidence and is chained FIRST, with ITS exit status
# -- not these steps' -- deciding whether the push itself is blocked.
STDIN_TMP="$(mktemp 2>/dev/null || mktemp -t rit-evidence)"
cat > "$STDIN_TMP"
HOOK_DIR="$(dirname "$0")"
CHAINED="$HOOK_DIR/pre-push.before-rit-evidence"
chained_status=0
if [ -x "$CHAINED" ]; then
  "$CHAINED" "$@" < "$STDIN_TMP"
  chained_status=$?
fi
rit evidence hook run "$@" < "$STDIN_TMP" || true
rit agents check >&2 || true
rit publish gate >&2 || true
rm -f "$STDIN_TMP"
exit "$chained_status"
`;
}

/** `rit evidence hook install [--command "<cmd>"]` */
export async function runEvidenceHookInstall(options, io) {
  const cwd = options.cwd ?? io.cwd;
  const inRepo = io.run("git", ["rev-parse", "--is-inside-work-tree"], cwd);
  if (!inRepo.ok || inRepo.output.trim() !== "true") {
    throw new CliError("`rit evidence hook install` must run inside a git checkout.", { code: "no_repo" });
  }
  const command = options.command || detectTestCommand(io, cwd);
  if (!command) {
    throw new CliError(
      'could not auto-detect a test command for this repo (looked for package.json/Cargo.toml/go.mod/pyproject.toml) -- pass one explicitly: `rit evidence hook install --command "npm test"`.',
      { code: "invalid_argument" }
    );
  }

  const configResult = io.run("git", ["config", "--local", "rithub.evidenceCommand", command], cwd);
  if (!configResult.ok) throw new CliError(`could not save the configured command (\`git config\` failed): ${configResult.output}`, { code: "git_config_failed" });

  const dir = hooksDir(io, cwd);
  const hookPath = `${dir}/pre-push`;
  const backupPath = `${dir}/pre-push.before-rit-evidence`;
  const existing = io.readFile(hookPath);
  let chained = false;
  if (existing && !existing.includes(HOOK_MARKER)) {
    // A real pre-existing hook, not ours -- preserve it rather than
    // silently deleting someone's own pre-push logic. Only back it up
    // once: re-running install (e.g. to change --command) must not let a
    // second backup overwrite the *original* hook with our own.
    if (!io.exists(backupPath)) io.writeFile(backupPath, existing, { mode: 0o755 });
    chained = true;
  } else {
    chained = io.exists(backupPath);
  }
  io.writeFile(hookPath, hookScriptBody(), { mode: 0o755 });
  return { command, hookPath, chained };
}

/** `rit evidence hook uninstall` */
export async function runEvidenceHookUninstall(options, io) {
  const cwd = options.cwd ?? io.cwd;
  const inRepo = io.run("git", ["rev-parse", "--is-inside-work-tree"], cwd);
  if (!inRepo.ok || inRepo.output.trim() !== "true") {
    throw new CliError("`rit evidence hook uninstall` must run inside a git checkout.", { code: "no_repo" });
  }
  const dir = hooksDir(io, cwd);
  const hookPath = `${dir}/pre-push`;
  const backupPath = `${dir}/pre-push.before-rit-evidence`;
  const existing = io.readFile(hookPath);
  if (!existing || !existing.includes(HOOK_MARKER)) {
    return { removed: false };
  }
  io.unlink(hookPath);
  let restored = false;
  if (io.exists(backupPath)) {
    io.writeFile(hookPath, io.readFile(backupPath), { mode: 0o755 });
    io.unlink(backupPath);
    restored = true;
  }
  io.run("git", ["config", "--local", "--unset", "rithub.evidenceCommand"], cwd);
  return { removed: true, restored };
}

/** `rit evidence hook run` -- invoked by the installed pre-push hook
 * itself (reading git's standard pre-push stdin protocol: one line per
 * ref being pushed, `<local ref> <local oid> <remote ref> <remote oid>`),
 * never meant to be typed by a person. Runs the configured command once
 * and posts it as evidence for every pushed ref whose local oid matches
 * the commit actually checked out right now -- the only case this can
 * test correctly without checking out a different commit underneath the
 * caller mid-push. Deliberately never throws and never signals failure
 * to its caller: every real failure (not logged in, no command
 * configured, not a Rithub remote, a network error) prints one line to
 * stderr and returns normally -- the installed hook script's own
 * `|| true` is a second, redundant safety net, not the only one. An
 * evidence-post failure must never look like, or cause, a failed push. */
export async function runEvidenceHookRun(options, io) {
  const cwd = options.cwd ?? io.cwd;
  try {
    const stdin = (await io.readStdin?.()) ?? "";
    const session = resolveSession(io, { apiUrl: options.apiUrl });
    if (!session) {
      io.err("rit evidence hook: not logged in (`rit login`) -- skipping automatic evidence post.");
      return { skipped: "not_logged_in" };
    }

    const headRes = io.run("git", ["rev-parse", "HEAD"], cwd);
    const head = headRes.ok ? headRes.output.trim().toLowerCase() : null;
    const pushedHead =
      head &&
      stdin
        .split("\n")
        .map((line) => line.trim())
        .filter(Boolean)
        .some((line) => {
          const parts = line.split(/\s+/);
          const localOid = parts[1];
          return typeof localOid === "string" && /^[0-9a-f]{40}$/i.test(localOid) && localOid.toLowerCase() === head;
        });
    if (!head || !pushedHead) {
      io.err("rit evidence hook: no pushed ref matches the commit currently checked out -- skipping (this hook only evidences the commit it's run from).");
      return { skipped: "no_matching_ref" };
    }

    const configuredRes = io.run("git", ["config", "--get", "rithub.evidenceCommand"], cwd);
    const configuredCommand = configuredRes.ok ? configuredRes.output.trim() : "";
    if (!configuredCommand) {
      io.err('rit evidence hook: no command configured (`git config rithub.evidenceCommand`) -- run `rit evidence hook install --command "<cmd>"` again.');
      return { skipped: "no_command" };
    }

    let repoArg;
    try {
      repoArg = resolveRepoArg(io, { apiUrl: options.apiUrl, cwd });
    } catch (err) {
      io.err(`rit evidence hook: ${err.message} -- skipping automatic evidence post.`);
      return { skipped: "no_repo" };
    }
    if (!repoArg.session) {
      io.err("rit evidence hook: not logged in -- skipping automatic evidence post.");
      return { skipped: "not_logged_in" };
    }

    const { exitCode, durationMs, output } = runShellCommand(configuredCommand, cwd);
    const { status, body } = await apiCall(
      io,
      repoArg.apiUrl,
      evidencePath(repoArg, `/commits/${encodeURIComponent(head)}`),
      { method: "POST", body: JSON.stringify({ command: configuredCommand, exit_code: exitCode, duration_ms: durationMs, output, source: "hook" }) },
      repoArg.session.token
    );
    if (status !== 201) {
      io.err(`rit evidence hook: could not post evidence (HTTP ${status}): ${body?.error ?? body?.message ?? "unknown error"}`);
      return { skipped: "post_failed", exit_code: exitCode };
    }
    io.out(`rit evidence hook: posted \`${configuredCommand}\` (exit ${exitCode}, ${durationMs}ms) as evidence for ${repoArg.owner}/${repoArg.repo}@${head.slice(0, 10)} -- ${repoArg.apiUrl}/${repoArg.owner}/${repoArg.repo}/commit/${head}`);
    return { posted: true, exit_code: exitCode, html_url: `${repoArg.apiUrl}/${repoArg.owner}/${repoArg.repo}/commit/${head}` };
  } catch (err) {
    io.err(`rit evidence hook: unexpected error (${err?.message ?? err}) -- never blocks a push.`);
    return { skipped: "error" };
  }
}
