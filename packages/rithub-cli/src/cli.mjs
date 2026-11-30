import { runInit, runClaim, CliError, DEFAULT_API_URL } from "./init.mjs";
import { runLogin, runLogout, runWhoami } from "./auth.mjs";
import { runClone, runRepoCreate, runPush } from "./repo.mjs";

const USAGE = `rit <command> [options]   (alias: rithub)

  init                               no account needed -- provisions a Rithub
                                      account, token and first repo, points
                                      this directory's git remote at it
  claim --email <you@example.com>    hands a human ownership of the account
                                      \`init\` created in this directory
  login [--token <token>]            sign in: paste a token from
                                      ${DEFAULT_API_URL}/user/settings/applications
                                      (or pass --token / set RITHUB_TOKEN)
  logout                             forget the saved token
  whoami                             print the account the saved/env token belongs to
  clone <owner/repo|repo> [dir]      clone a repo (bare name = your own account)
  repo create <name> [--private]     create a repo on Rithub (needs a token
    [--description <text>]           with the "write:user" scope)
  push [--private] [--name <name>]   create the repo if missing (needs
                                      "write:user" for that), add a \`rithub\`
                                      remote, push the current branch
  help, --help, -h                   show this
  --version, -v                      print the CLI version

Flags on any command: --json (machine-readable output), --api-url <url>
(or RITHUB_API_URL env, default ${DEFAULT_API_URL}).`;

function toKey(flag) {
  return flag.replace(/^--/, "").replace(/-([a-z])/g, (_, c) => c.toUpperCase());
}

/** One small generic parser for every command: declare which flags take a
 * value and which are booleans, everything else positional goes in `_`.
 * Keeps each command's own code free of argv-walking boilerplate. */
function parseFlags(argv, { valueFlags = [], boolFlags = [] } = {}) {
  const out = { _: [] };
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (boolFlags.includes(arg)) {
      out[toKey(arg)] = true;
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
  try {
    if (command === "--version" || command === "-v") {
      io.out(io.version ?? "unknown");
      return 0;
    }
    if (command === "help" || command === "--help" || command === "-h") {
      io.out(USAGE);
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
      const args = parseFlags(rest, { valueFlags: ["--token", "--api-url"], boolFlags: ["--json"] });
      const result = await runLogin({ token: args.token, apiUrl: args.apiUrl }, io);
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
      if (subcommand !== "create") {
        throw new CliError(subcommand ? `unknown \`rit repo\` subcommand "${subcommand}" (only "create" exists)` : "`rit repo create <name>` needs a subcommand", { code: "invalid_argument" });
      }
      const args = parseFlags(repoRest, { valueFlags: ["--description", "--api-url"], boolFlags: ["--private", "--json"] });
      const [name] = args._;
      if (!name) throw new CliError("`rit repo create` needs a name: `rit repo create <name>`", { code: "invalid_argument" });
      const result = await runRepoCreate({ name, private: args.private, description: args.description, apiUrl: args.apiUrl }, io);
      io.out(args.json ? JSON.stringify(result) : `Created ${result.owner}/${result.repo} -> ${result.html_url}\nClone: ${result.clone_url}`);
      return 0;
    }

    if (command === "push") {
      const args = parseFlags(rest, { valueFlags: ["--name", "--api-url"], boolFlags: ["--private", "--json"] });
      const result = await runPush({ name: args.name, private: args.private, apiUrl: args.apiUrl, cwd: io.cwd }, io);
      if (args.json) {
        io.out(JSON.stringify(result));
      } else {
        if (result.created) io.out(`Created ${result.owner}/${result.repo} on Rithub.`);
        io.out(`Pushed ${result.branch} -> ${result.html_url}`);
      }
      return 0;
    }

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
