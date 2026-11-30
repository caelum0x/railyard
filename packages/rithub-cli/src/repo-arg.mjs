// Every gh-parity command that acts on one repo (issue/change/release/
// branch/label/milestone/secret/webhook) needs an owner+repo pair. `gh`
// itself infers it from the current directory's git remote unless
// `--repo owner/name` is given; this is that same lookup for Rithub.
import { CliError } from "./init.mjs";
import { resolveSession } from "./config.mjs";

const NAME_RE = /^[A-Za-z0-9._-]{1,100}$/;

export function parseOwnerRepo(value) {
  if (typeof value !== "string") return null;
  const parts = value.split("/").filter(Boolean);
  if (parts.length !== 2 || !NAME_RE.test(parts[0]) || !NAME_RE.test(parts[1])) return null;
  return { owner: parts[0], repo: parts[1].replace(/\.git$/, "") };
}

/** Pulls `{ owner, repo }` out of a git remote URL, https or ssh, with or
 * without a `.git` suffix -- `https://rithub.dev/owner/repo.git`,
 * `git@rithub.dev:owner/repo.git`, or the same shapes with a token
 * embedded in the https form. Returns `null` for anything else (a remote
 * pointing at a different host entirely, e.g. a GitHub `origin` living
 * alongside a Rithub `rithub` remote in the same checkout). */
export function parseRemoteUrl(url, apiHost) {
  if (typeof url !== "string") return null;
  const sshMatch = url.match(/^git@([^:]+):(.+)$/);
  const path = sshMatch ? sshMatch[2] : (() => {
    try {
      const u = new URL(url);
      return u.host === apiHost ? u.pathname.replace(/^\/+/, "") : null;
    } catch {
      return null;
    }
  })();
  if (sshMatch && sshMatch[1] !== apiHost) return null;
  if (!path) return null;
  const parsed = parseOwnerRepo(path.replace(/\.git$/, ""));
  return parsed;
}

/** `--repo owner/name` wins if given; otherwise reads `git remote -v` in
 * `cwd` and uses the first remote that points at the configured Rithub
 * host -- the `rithub` remote `rit push` sets up if present, else whatever
 * matches first. Throws a clear, actionable error rather than letting a
 * later API call fail with a confusing 404. */
export function resolveRepoArg(io, options) {
  const session = resolveSession(io, { apiUrl: options.apiUrl });
  const apiUrl = session?.apiUrl ?? (options.apiUrl ?? io.env.RITHUB_API_URL ?? "https://rithub.dev").replace(/\/+$/, "");
  const apiHost = new URL(apiUrl).host;

  if (options.repo) {
    const target = parseOwnerRepo(options.repo);
    if (!target) throw new CliError(`--repo "${options.repo}" doesn't look like owner/name`, { code: "invalid_argument" });
    return { ...target, apiUrl, session };
  }

  const remotes = io.run("git", ["remote", "-v"], options.cwd ?? io.cwd);
  if (remotes.ok) {
    const lines = remotes.output.split("\n").filter((l) => l.includes("(fetch)"));
    const candidates = lines
      .map((l) => {
        const [name, url] = l.split(/\s+/);
        return { name, parsed: parseRemoteUrl(url, apiHost) };
      })
      .filter((c) => c.parsed);
    const best = candidates.find((c) => c.name === "rithub") ?? candidates.find((c) => c.name === "origin") ?? candidates[0];
    if (best) return { ...best.parsed, apiUrl, session };
  }

  throw new CliError(
    `could not work out owner/repo -- pass --repo <owner/name>, or run this inside a checkout with a git remote pointing at ${apiHost}`,
    { code: "no_repo" }
  );
}

/** Repo-scoped commands all need a token (issues/PRs/releases are visible
 * for public repos without one, but creating/editing anything needs
 * write access) -- shared check so each command doesn't repeat it. */
export function requireSession(repoArg) {
  if (!repoArg.session) throw new CliError("not logged in -- run `rit login` first", { code: "not_logged_in" });
  return repoArg.session;
}
