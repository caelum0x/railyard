import { runInit, runClaim, CliError, DEFAULT_API_URL } from "./init.mjs";
import { runSignup } from "./signup.mjs";
import { runLogin, runLogout, runWhoami } from "./auth.mjs";
import { runClone, runRepoCreate, runPush } from "./repo.mjs";
import { runWorkCommand, runRepoWorkCommand } from "./cli-work.mjs";
import { runPushApprove, runPushDeny, runPushStatus, runPushList, markAgentSessionIfNeeded } from "./push-approval.mjs";
import { runExport } from "./export.mjs";
import { runEvidenceReport, runEvidenceList, runEvidenceHookInstall, runEvidenceHookUninstall, runEvidenceHookRun } from "./evidence.mjs";
import { runPublishGateCheck } from "./publishGate.mjs";
import { runAgentsGenerate, runAgentsCheck } from "./agentsGenerate.mjs";
import { runBanRecovery } from "./banRecovery.mjs";
import { runReviewQueue } from "./reviewRequest.mjs";

const USAGE = `rit <command> [options]   (alias: rithub)

  signup                             no browser, no CAPTCHA, ever. Bare: same
                                      as \`init\` below (zero-human, a proof-
                                      of-work challenge, no email). With
                                      --email <you@x.com>: mails a one-time
                                      code (no account yet). With --verify
                                      <code>: completes that email, mints a
                                      real account bound to it, no \`claim\`
                                      step needed afterward.
  init                               no account needed -- provisions a Rithub
                                      account, token and first repo, points
                                      this directory's git remote at it
  claim --email <you@example.com>    hands a human ownership of the account
                                      \`init\` created in this directory
  login [--token <token>] [--agent]  sign in: opens a browser for a real
                                      device-code sign-in at ${DEFAULT_API_URL}/device
                                      (defaults to an agent-identity token --
                                      a held push for --force/protected/
                                      delete -- unless the human ticks "this
                                      is me" on that page; --agent removes
                                      that choice, for a scripted/CI caller)
                                      (or pass --token / set RITHUB_TOKEN --
                                      required on a non-interactive session;
                                      --paste-token falls back to pasting a
                                      token from /user/settings/applications)
  logout                             forget the saved token
  whoami                             print the account the saved/env token belongs to
  clone <owner/repo|repo> [dir]      clone a repo (bare name = your own account)
  push [--private] [--name <name>]   create the repo if missing (needs
      [--to <branch>] [--force]      "write:user" for that), add a \`rithub\`
      [--reason <text>]              remote, push the current branch (or
                                      \`--to\` another one). With
                                      RITHUB_AGENT_SESSION_ID set, pushes
                                      land on agent/<sessionId> automatically
                                      -- parallel agent sessions never
                                      collide. A \`--force\` push, or one to a
                                      protected branch (the repo default, or
                                      main/master, or RITHUB_PROTECTED_BRANCHES),
                                      made with a session id set, is held for
                                      a human to approve instead of landing.
                                      A gateway-timeout-shaped failure (a
                                      large/slow push hitting Cloudflare's
                                      ~100s limit) retries automatically
                                      with backoff; if it still fails, the
                                      exact SSH fallback command
                                      (bypasses the HTTP path entirely) is
                                      printed (plans/railyard.md idea 5).
  push approve|deny|status <id>      act on a held push/branch-delete
  push list --owner <o> --repo <r>   [--status pending|approved|denied]
  evidence report [--sha <sha>]      runs <command>, posts its real exit
      -- <command> [args...]         code/duration/output as evidence on
                                      that commit's Changes panel (needs
                                      write access to the repo)
  evidence list [--sha <sha>|        shows evidence already posted for a
      --pull <number>]               commit (default: HEAD) or a whole PR
  evidence hook install              installs a git pre-push hook that runs
      [--command "<cmd>"]            <cmd> (auto-detected from package.json/
                                      Cargo.toml/go.mod/pyproject.toml if
                                      omitted) on every real \`git push\` and
                                      posts its real result as evidence
                                      (source: hook); also runs \`rit agents
                                      check\` and \`rit publish gate\`,
                                      warning on stderr if either flags
                                      something -- no further step, ever,
                                      after install; never blocks the push,
                                      and preserves any pre-push hook
                                      already there
  evidence hook uninstall            removes that hook (restores a previous
                                      pre-push hook it replaced, if any)
  publish gate [--sha <sha>]         pre-publish check for AI-authored
                                      commits (plans/railyard.md idea 3): a
                                      human-authored commit always passes;
                                      an AI-co-authored one needs a passing
                                      \`rit evidence\` report on file for
                                      that exact commit, or this exits 1
                                      with a clear reason -- run right
                                      before \`npm publish\`/\`twine upload\`
                                      in a workflow or by hand
  agents generate                    writes/refreshes AGENTS.md from real
                                      repo facts (package.json scripts/
                                      deps, top-level layout), stamped with
                                      a fingerprint (plans/railyard.md idea 4)
  agents check                       exits 1 with a reason if AGENTS.md's
                                      stamped fingerprint no longer matches
                                      the real repo ("agents.md out of
                                      date") -- wire into CI or a pre-push
                                      hook the same way \`rit evidence hook
                                      install\` already does
  export [--output <path>]           one archive: every repo you own as a
                                      real git bundle (+ wiki), issues/
                                      pulls/releases+assets as documented
                                      JSON. \`export --nightly on|off\`
                                      toggles a 7-day-retained nightly copy
                                      kept server-side instead of exporting.
  recover-github <directory>         GitHub ban-recovery wizard
      [--private] [--max-depth <n>]  (plans/railyard.md idea 6): scans
                                      <directory> for real local git
                                      repos (depth 4 by default) and
                                      \`git push --mirror\`s each one into
                                      a freshly created Rithub repo,
                                      straight from local disk -- needs no
                                      GitHub access of any kind, which a
                                      suspended account genuinely has none
                                      of (GitHub's own API and anonymous
                                      git clone both refuse a suspended
                                      account's repos, confirmed live)

  repo <cmd>       create|list|view|fork|delete|rename|edit|archive|sync|sync-now|import
  issue <cmd>      list|create|view|close|reopen|edit|comment
  change <cmd>     list|create|view|checkout|diff|merge|close|comment|review approve|triage|request-review
                    (alias: pr -- same subcommands; triage drafts the title/
                    body + risk labels from the real diff, no hand-written PR;
                    request-review <number> labels a flagged Change
                    "needs-human-review", visible in \`rit review-queue\`)
  review-queue [--limit <n>]    every open Change, across every repo you can
                    read, labeled "needs-human-review" -- plans/railyard.md
                    idea 10: pick one up fast, no payment/marketplace, just
                    a real visible queue a reviewer can browse
  release <cmd>    list|create|view|delete
  branch <cmd>     list|delete|protect
  label <cmd>      list|create
  milestone <cmd>  list|create
  key <cmd>        list|add
  secret <cmd>     list|set
  webhook <cmd>    list|create
  org <cmd>        list|view
  user <cmd>       view
  search <cmd>     repos|issues|code [--repo o/n] [--lang ext] [--page n]
  status           your assigned issues, open changes, and review requests
  browse [issue|change <number>] [--print-url]
  api <path> [--method <m>] [--field k=v]... [--input -|@file]

  help, --help, -h                   show this (each command above also
                                      takes its own \`help\`/no-args for its
                                      full flag list)
  --version, -v                      print the CLI version

Flags on any command: --json (machine-readable output), --repo <owner/name>
(repo-scoped commands -- overrides inferring it from the current directory's
git remote), --api-url <url> (or RITHUB_API_URL env, default ${DEFAULT_API_URL}).`;

export function toKey(flag) {
  return flag.replace(/^--/, "").replace(/-([a-z])/g, (_, c) => c.toUpperCase());
}

/** One small generic parser for every command: declare which flags take a
 * value and which are booleans, everything else positional goes in `_`.
 * Keeps each command's own code free of argv-walking boilerplate.
 * `repeatableFlags` (e.g. `--asset`, `-f`) collect every occurrence into an
 * array instead of only keeping the last one. */
export function parseFlags(argv, { valueFlags = [], boolFlags = [], repeatableFlags = [] } = {}) {
  const out = { _: [] };
  for (const flag of repeatableFlags) out[toKey(flag)] = [];
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (boolFlags.includes(arg)) {
      out[toKey(arg)] = true;
    } else if (repeatableFlags.includes(arg)) {
      out[toKey(arg)].push(argv[++i]);
    } else if (valueFlags.includes(arg)) {
      out[toKey(arg)] = argv[++i];
    } else if (arg.startsWith("--")) {
      throw new CliError(`unknown option ${arg}`, { code: "invalid_argument" });
    } else {
      out._.push(arg);
    }
  }
  return out;
}

export async function main(argv, io) {
  const [command, ...rest] = argv;
  // RIT-ACT gap 1 (server-side enforcement, 2026-12-01): mark this
  // session's token as agent-attributed before running ANY command, not
  // just `push`/`branch delete` -- so even a session's first action marks
  // the token before a later raw `git push` with the same credential
  // could reach the server unheld. No-op (not even a network call) unless
  // RITHUB_AGENT_SESSION_ID is set. See push-approval.mjs's header comment.
  if (command !== "--version" && command !== "-v" && command !== "help" && command !== "--help" && command !== "-h") {
    await markAgentSessionIfNeeded(io);
  }
  try {
    if (command === "--version" || command === "-v") {
      io.out(io.version ?? "unknown");
      return 0;
    }
    if (command === "help" || command === "--help" || command === "-h") {
      io.out(USAGE);
      return 0;
    }

    if (command === "signup") {
      const args = parseFlags(rest, { valueFlags: ["--repo", "--email", "--verify", "--api-url"], boolFlags: ["--json"] });
      const { kind, result } = await runSignup({ repoName: args.repo, email: args.email, code: args.verify, apiUrl: args.apiUrl ?? io.env.RITHUB_API_URL ?? DEFAULT_API_URL, cwd: io.cwd }, io);
      if (args.json) {
        io.out(JSON.stringify(result));
      } else if (kind === "email-start") {
        io.out(`Code sent to ${result.email} -- check your inbox, then run: rit signup --verify <code>`);
      } else if (kind === "verify") {
        io.out(`Live in ${result.solved_in_seconds ?? "?"}s: ${result.username} (${result.email}) -> ${result.html_url}`);
        io.out(`git remote 'origin' set to ${result.repo}. Next: git add -A && git commit -m "first commit" && git push -u origin ${result.branch ?? "main"}`);
      } else {
        io.out(result.reused ? `Reusing ${result.username}/${result.repo?.split("/")?.[1] ?? "first-repo"} (from ${".rithub/agent.json"}).` : `Live in ${result.solved_in_seconds ?? "?"}s: ${result.username} -> ${result.html_url}`);
        io.out(`git remote 'origin' set to ${result.repo}. Next: git add -A && git commit -m "first commit" && git push -u origin ${result.branch ?? "main"}`);
        if (!result.reused) {
          io.out(`Unclaimed: a small repo quota applies. Keep this account: rithub claim --email you@example.com (or next time, \`rit signup --email you@x.com\`)`);
        }
      }
      return 0;
    }

    if (command === "init") {
      const args = parseFlags(rest, { valueFlags: ["--repo", "--api-url"], boolFlags: ["--json"] });
      const result = await runInit({ repoName: args.repo, apiUrl: args.apiUrl ?? io.env.RITHUB_API_URL ?? DEFAULT_API_URL, cwd: io.cwd }, io);
      if (args.json) {
        io.out(JSON.stringify(result));
      } else {
        io.out(result.reused ? `Reusing ${result.username}/${result.repo?.split("/")?.[1] ?? "first-repo"} (from ${".rithub/agent.json"}).` : `Live in ${result.solved_in_seconds ?? "?"}s: ${result.username} -> ${result.html_url}`);
        io.out(`git remote 'origin' set to ${result.repo}. Next: git add -A && git commit -m "first commit" && git push -u origin ${result.branch ?? "main"}`);
        if (!result.reused) {
          io.out(`Unclaimed: a small repo quota applies. Keep this account: rithub claim --email you@example.com`);
        }
      }
      return 0;
    }

    if (command === "claim") {
      const args = parseFlags(rest, { valueFlags: ["--email", "--api-url"], boolFlags: ["--json"] });
      const result = await runClaim({ email: args.email, cwd: io.cwd }, io);
      io.out(args.json ? JSON.stringify(result) : `Claimed ${result.username} as ${result.email}. ${result.next}`);
      return 0;
    }

    if (command === "login") {
      const args = parseFlags(rest, { valueFlags: ["--token", "--api-url"], boolFlags: ["--json", "--paste-token", "--agent"] });
      const result = await runLogin({ token: args.token, apiUrl: args.apiUrl, pasteToken: args.pasteToken, agent: args.agent }, io);
      io.out(args.json ? JSON.stringify(result) : `Logged in as ${result.username} on ${result.apiUrl}.`);
      return 0;
    }

    if (command === "logout") {
      const args = parseFlags(rest, { boolFlags: ["--json"] });
      const result = await runLogout({}, io);
      io.out(args.json ? JSON.stringify(result) : result.username ? `Logged out ${result.username}.` : "Already logged out.");
      return 0;
    }

    if (command === "whoami") {
      const args = parseFlags(rest, { boolFlags: ["--json"] });
      const result = await runWhoami({}, io);
      io.out(args.json ? JSON.stringify(result) : `${result.username} (${result.apiUrl})`);
      return 0;
    }

    if (command === "export") {
      const args = parseFlags(rest, { valueFlags: ["--output", "--nightly", "--api-url"], boolFlags: ["--json"] });
      const result = await runExport({ output: args.output, nightly: args.nightly, apiUrl: args.apiUrl }, io);
      if (args.json) {
        io.out(JSON.stringify(result));
      } else if ("nightly" in result) {
        io.out(`Nightly export copy ${result.nightly ? "enabled" : "disabled"}.`);
      } else {
        io.out(`Exported to ${result.output} (${result.size_bytes} bytes): ${result.totals?.repos ?? "?"} repo(s), ${result.totals?.issues ?? "?"} issue(s), ${result.totals?.pulls ?? "?"} pull(s), ${result.totals?.releases ?? "?"} release(s).`);
      }
      return 0;
    }

    if (command === "publish") {
      const [subcommand, ...pubRest] = rest;
      if (subcommand === "gate") {
        const args = parseFlags(pubRest, { valueFlags: ["--repo", "--sha", "--api-url"], boolFlags: ["--json"] });
        const result = await runPublishGateCheck({ repo: args.repo, sha: args.sha, apiUrl: args.apiUrl, cwd: io.cwd }, io);
        if (args.json) {
          io.out(JSON.stringify(result));
        } else {
          io.out(`${result.allowed ? "ALLOWED" : "BLOCKED"} ${result.sha.slice(0, 10)}${result.agent ? ` (agent: ${result.agent})` : ""} -- ${result.reason}`);
        }
        return result.allowed ? 0 : 1;
      }
      throw new CliError(`unknown \`rit publish\` subcommand "${subcommand ?? ""}" -- only \`gate\` exists`, { code: "invalid_argument" });
    }

    if (command === "agents") {
      const [subcommand] = rest;
      const args = parseFlags(rest.slice(1), { boolFlags: ["--json"] });
      if (subcommand === "generate") {
        const result = await runAgentsGenerate({ cwd: io.cwd }, io);
        io.out(args.json ? JSON.stringify(result) : `${result.existed ? "Updated" : "Created"} ${result.path} (fingerprint ${result.fingerprint}, commit ${result.commitSha}).`);
        return 0;
      }
      if (subcommand === "check") {
        const result = await runAgentsCheck({ cwd: io.cwd }, io);
        io.out(args.json ? JSON.stringify(result) : result.reason);
        return result.upToDate ? 0 : 1;
      }
      throw new CliError(`unknown \`rit agents\` subcommand "${subcommand ?? ""}" -- only \`generate\`/\`check\` exist`, { code: "invalid_argument" });
    }

    if (command === "review-queue") {
      const args = parseFlags(rest, { valueFlags: ["--limit", "--api-url"], boolFlags: ["--json"] });
      const result = await runReviewQueue({ limit: args.limit ? Number(args.limit) : undefined, apiUrl: args.apiUrl }, io);
      if (args.json) {
        io.out(JSON.stringify(result));
      } else if (!result.items.length) {
        io.out("No open Changes are waiting for a human review right now.");
      } else {
        for (const item of result.items) io.out(`${item.repo}#${item.number}  ${item.title}  -- ${item.html_url} (by ${item.author ?? "unknown"}, ${item.created_at})`);
      }
      return 0;
    }

    if (command === "recover-github") {
      const args = parseFlags(rest, { valueFlags: ["--max-depth", "--api-url"], boolFlags: ["--private", "--json"] });
      const directory = args._[0];
      const result = await runBanRecovery({ directory, private: args.private, maxDepth: args.maxDepth ? Number(args.maxDepth) : undefined, apiUrl: args.apiUrl }, io);
      if (args.json) {
        io.out(JSON.stringify(result));
      } else {
        io.out(`Scanned ${result.scanned} local repo(s) under ${directory}.`);
        for (const r of result.results) {
          const bits = [r.name ?? r.path.split("/").pop(), r.status];
          if (r.reason) bits.push(r.reason);
          if (r.html_url) bits.push(r.html_url);
          io.out(`  ${bits.join(" -- ")}`);
        }
        const totalsLine = Object.entries(result.totals).map(([k, v]) => `${v} ${k}`).join(", ") || "nothing found";
        io.out(`Done: ${totalsLine}.`);
      }
      return Object.keys(result.totals).some((k) => k === "failed") ? 1 : 0;
    }

    if (command === "evidence") {
      const [subcommand, ...evRest] = rest;
      if (subcommand === "report") {
        const sepIdx = evRest.indexOf("--");
        const flagArgs = sepIdx === -1 ? evRest : evRest.slice(0, sepIdx);
        const commandArgs = sepIdx === -1 ? [] : evRest.slice(sepIdx + 1);
        const args = parseFlags(flagArgs, { valueFlags: ["--repo", "--sha", "--api-url", "--source"], boolFlags: ["--json"] });
        if (!commandArgs.length) throw new CliError("`rit evidence report` needs a command: `rit evidence report -- <command> [args...]`", { code: "invalid_argument" });
        const result = await runEvidenceReport({ repo: args.repo, sha: args.sha, apiUrl: args.apiUrl, source: args.source, commandArgs, cwd: io.cwd }, io);
        if (args.json) {
          io.out(JSON.stringify(result));
        } else {
          const bits = [];
          if (result.output_truncated) bits.push("output truncated");
          if (result.redacted_count) bits.push(`${result.redacted_count} secret(s) redacted`);
          io.out(`Reported exit ${result.exit_code} (${result.duration_ms}ms) for ${result.owner}/${result.repo}@${result.sha.slice(0, 10)}${bits.length ? ` (${bits.join(", ")})` : ""} -- ${result.html_url}`);
        }
        return 0;
      }
      if (subcommand === "list") {
        const args = parseFlags(evRest, { valueFlags: ["--repo", "--sha", "--pull", "--api-url"], boolFlags: ["--json"] });
        const result = await runEvidenceList({ repo: args.repo, sha: args.sha, pull: args.pull, apiUrl: args.apiUrl, cwd: io.cwd }, io);
        if (args.json) {
          io.out(JSON.stringify(result));
        } else if (!result.evidence?.length) {
          io.out("No evidence reported yet.");
        } else {
          for (const e of result.evidence) io.out(`${e.created_at}  ${e.sha.slice(0, 10)}  exit ${e.exit_code} (${e.duration_ms}ms)  ${e.command}  -- reported by ${e.reported_by}${e.source && e.source !== "manual" ? ` (via ${e.source})` : ""}`);
        }
        return 0;
      }
      if (subcommand === "hook") {
        const [hookSub, ...hookRest] = evRest;
        if (hookSub === "install") {
          const args = parseFlags(hookRest, { valueFlags: ["--command"], boolFlags: ["--json"] });
          const result = await runEvidenceHookInstall({ command: args.command, cwd: io.cwd }, io);
          if (args.json) {
            io.out(JSON.stringify(result));
          } else {
            io.out(`Installed a pre-push hook: runs \`${result.command}\` on every push and posts the real result to Rithub as evidence (source: hook).${result.chained ? " Your existing pre-push hook was preserved and still runs (and still decides whether a push is blocked)." : ""}`);
          }
          return 0;
        }
        if (hookSub === "uninstall") {
          const args = parseFlags(hookRest, { boolFlags: ["--json"] });
          const result = await runEvidenceHookUninstall({ cwd: io.cwd }, io);
          if (args.json) {
            io.out(JSON.stringify(result));
          } else if (!result.removed) {
            io.out("No rit-evidence pre-push hook was installed here.");
          } else {
            io.out(`Removed the rit-evidence pre-push hook.${result.restored ? " Your previous pre-push hook was restored." : ""}`);
          }
          return 0;
        }
        if (hookSub === "run") {
          // Internal: invoked by the installed hook script itself, reading
          // git's pre-push stdin protocol. Deliberately always returns 0 --
          // see evidence.mjs's runEvidenceHookRun for why an evidence-post
          // failure here must never look like, or cause, a failed push.
          await runEvidenceHookRun({ cwd: io.cwd }, io);
          return 0;
        }
        throw new CliError(`unknown \`rit evidence hook\` subcommand "${hookSub}" -- try "install" or "uninstall"`, { code: "invalid_argument" });
      }
      throw new CliError(`unknown \`rit evidence\` subcommand "${subcommand}" -- try "report", "list", or "hook"`, { code: "invalid_argument" });
    }

    if (command === "clone") {
      const args = parseFlags(rest, { valueFlags: ["--api-url"], boolFlags: ["--json"] });
      const [target, dir] = args._;
      if (!target) throw new CliError("`rit clone` needs a repo: `rit clone <owner/repo|repo> [dir]`", { code: "invalid_argument" });
      const result = await runClone({ target, dir, apiUrl: args.apiUrl }, io);
      io.out(args.json ? JSON.stringify(result) : `Cloned ${result.owner}/${result.repo} into ${result.dir}.`);
      return 0;
    }

    if (command === "repo") {
      const [subcommand, ...repoRest] = rest;
      if (subcommand === "create") {
        const args = parseFlags(repoRest, { valueFlags: ["--description", "--api-url"], boolFlags: ["--private", "--json"] });
        const [name] = args._;
        if (!name) throw new CliError("`rit repo create` needs a name: `rit repo create <name>`", { code: "invalid_argument" });
        const result = await runRepoCreate({ name, private: args.private, description: args.description, apiUrl: args.apiUrl }, io);
        io.out(args.json ? JSON.stringify(result) : `Created ${result.owner}/${result.repo} -> ${result.html_url}\nClone: ${result.clone_url}`);
        return 0;
      }
      // Everything else under `rit repo` (list/view/fork/delete/rename/edit/
      // archive/sync/sync-now/import) lives in src/cli-work.mjs.
      const code = await runRepoWorkCommand(subcommand, repoRest, io);
      if (code !== null) return code;
      throw new CliError(`unknown \`rit repo\` subcommand "${subcommand}"`, { code: "invalid_argument" });
    }

    if (command === "push" && ["approve", "deny", "status", "list"].includes(rest[0])) {
      const [subcommand, ...pushRest] = rest;
      if (subcommand === "list") {
        const args = parseFlags(pushRest, { valueFlags: ["--owner", "--repo", "--status", "--api-url"], boolFlags: ["--json"] });
        const approvals = await runPushList({ owner: args.owner, repo: args.repo, status: args.status, apiUrl: args.apiUrl }, io);
        if (args.json) io.out(JSON.stringify(approvals));
        else if (!approvals.length) io.out("No held pushes.");
        else for (const a of approvals) io.out(`${a.id}  ${a.status.padEnd(9)} ${a.owner}/${a.repo} ${a.action}${a.forced ? "(force)" : ""} -> ${a.target_ref.replace("refs/heads/", "")}  by ${a.requested_by}`);
        return 0;
      }
      const args = parseFlags(pushRest, { valueFlags: ["--api-url"], boolFlags: ["--json"] });
      const [id] = args._;
      if (!id) throw new CliError(`\`rit push ${subcommand}\` needs an id: \`rit push ${subcommand} <id>\``, { code: "invalid_argument" });
      const runner = { approve: runPushApprove, deny: runPushDeny, status: runPushStatus }[subcommand];
      const result = await runner({ id, apiUrl: args.apiUrl }, io);
      if (args.json) {
        io.out(JSON.stringify(result));
      } else if (subcommand === "approve") {
        io.out(`Approved -- landed on ${result.owner}/${result.repo} ${result.target_ref.replace("refs/heads/", "")}.`);
      } else if (subcommand === "deny") {
        io.out(`Denied -- ${result.owner}/${result.repo} ${result.target_ref.replace("refs/heads/", "")} was never touched.`);
      } else {
        io.out(`${result.id}  ${result.status}  ${result.owner}/${result.repo} ${result.action} -> ${result.target_ref.replace("refs/heads/", "")}  requested by ${result.requested_by}${result.decided_by ? ` -- decided by ${result.decided_by}` : ""}`);
      }
      return 0;
    }

    if (command === "push") {
      const args = parseFlags(rest, { valueFlags: ["--name", "--to", "--reason", "--api-url"], boolFlags: ["--private", "--force", "--json"] });
      const result = await runPush({ name: args.name, private: args.private, to: args.to, force: args.force, reason: args.reason, apiUrl: args.apiUrl, cwd: io.cwd }, io);
      if (args.json) {
        io.out(JSON.stringify(result));
      } else {
        if (result.created) io.out(`Created ${result.owner}/${result.repo} on Rithub.`);
        if (result.held) {
          io.out(`Held for human approval: ${result.approval.html_url}`);
          io.out(`Approve with \`rit push approve ${result.approval.id}\`, deny with \`rit push deny ${result.approval.id}\`.`);
        } else {
          io.out(`Pushed ${result.branch} -> ${result.html_url}`);
        }
      }
      return 0;
    }

    const workCode = await runWorkCommand(command, rest, io);
    if (workCode !== null) return workCode;

    io.err(USAGE);
    return command ? 1 : 0;
  } catch (err) {
    if (err instanceof CliError) {
      io.err(`rit ${command ?? ""}: ${err.message}`);
      return 1;
    }
    io.err(`rit: unexpected error: ${err.message}`);
    return 1;
  }
}
