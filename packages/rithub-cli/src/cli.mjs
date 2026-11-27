import { runInit, runClaim, CliError, DEFAULT_API_URL } from "./init.mjs";

const USAGE = `rithub init [--repo <name>] [--api-url <url>] [--json]
rithub claim --email <you@example.com> [--json]

init:   no account needed -- provisions a Rithub account, an access
        token and a first repo, and points this directory's git remote
        at it. Re-running it in the same directory reuses the account.
        A small quota applies until a human claims it.
claim:  hands a real human ownership of the account \`init\` created in
        this directory. After claiming, set a password at
        https://rithub.dev/user/forgot_password with the same email.`;

function parseArgs(argv) {
  const out = { json: false, email: undefined, repo: undefined, apiUrl: undefined };
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === "--json") out.json = true;
    else if (arg === "--repo") out.repo = argv[++i];
    else if (arg === "--api-url") out.apiUrl = argv[++i];
    else if (arg === "--email") out.email = argv[++i];
    else throw new CliError(`unknown option ${arg}`, { code: "invalid_argument" });
  }
  return out;
}

export async function main(argv, io) {
  const [command, ...rest] = argv;
  try {
    if (command === "init") {
      const args = parseArgs(rest);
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
      const args = parseArgs(rest);
      const result = await runClaim({ email: args.email, cwd: io.cwd }, io);
      io.out(args.json ? JSON.stringify(result) : `Claimed ${result.username} as ${result.email}. ${result.next}`);
      return 0;
    }
    io.err(USAGE);
    return command ? 1 : 0;
  } catch (err) {
    if (err instanceof CliError) {
      io.err(`rithub ${command ?? ""}: ${err.message}`);
      return 1;
    }
    io.err(`rithub: unexpected error: ${err.message}`);
    return 1;
  }
}
