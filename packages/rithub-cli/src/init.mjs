// `npx rithub init` -- an AI agent (or a person) gets a real Rithub
// account, a scoped access token and a first repo with no human in the
// loop: one POST to the agent-signup route rithub-mcp exposes next to
// /mcp (apps/rithub-mcp/src/agentSignup.mjs). Mirrors the shape of
// `npx scribase init --temp` (edge-repos/scribase-cli/src/cli/init.ts):
// no sign-in, a small quota, a later claim step for a human to take over.
import { solveChallenge } from "./pow.mjs";

export const DEFAULT_API_URL = "https://rithub.dev";
const STATE_DIR = ".rithub";
export const STATE_FILE = `${STATE_DIR}/agent.json`;

export class CliError extends Error {
  constructor(message, { code = "error" } = {}) {
    super(message);
    this.code = code;
  }
}

export function join(root, relative) {
  return `${root.replace(/\/+$/, "")}/${relative}`;
}

/** Shared by `rit init`/`rit signup` (this file) and `rit signup --email`/`--verify`
 * (src/signup.mjs) -- one small JSON-fetch helper so both paths talk to the
 * same `/agent-signup*` family of routes the same way. */
export async function callJson(io, baseUrl, path, init) {
  const res = await io.fetchImpl(`${baseUrl}${path}`, {
    ...init,
    headers: { accept: "application/json", "user-agent": "rithub-cli", ...(init?.body ? { "content-type": "application/json" } : {}), ...(init?.headers ?? {}) },
  });
  const text = await res.text();
  let body = null;
  try {
    body = text ? JSON.parse(text) : null;
  } catch {
    body = { error: text.slice(0, 200) };
  }
  return { status: res.status, body };
}

export function readState(io, cwd) {
  const text = io.readFile(join(cwd, STATE_FILE));
  if (!text) return null;
  try {
    const value = JSON.parse(text);
    return value?.username && value?.token && value?.git_remote ? value : null;
  } catch {
    return null;
  }
}

export function ensureGitignored(io, cwd) {
  const path = join(cwd, ".gitignore");
  const current = io.readFile(path) ?? "";
  if (current.split("\n").some((line) => line.trim() === STATE_DIR || line.trim() === `${STATE_DIR}/`)) return;
  const next = current.length > 0 && !current.endsWith("\n") ? `${current}\n${STATE_DIR}/\n` : `${current}${STATE_DIR}/\n`;
  io.writeFile(path, next);
}

/** Points `cwd`'s git remote named `remoteName` (default `origin`, overridden
 * by `rit push` to `rithub` so it doesn't collide with a GitHub `origin`
 * already set in the same checkout) at `gitRemote`, git-init'ing first if
 * `cwd` isn't a repo yet. Exported for `src/repo.mjs` (`rit push`) to reuse
 * rather than re-implement. */
export function setGitRemote(io, cwd, gitRemote, remoteName = "origin") {
  const inGitRepo = io.run("git", ["rev-parse", "--is-inside-work-tree"], cwd).ok;
  if (!inGitRepo) {
    const init = io.run("git", ["init"], cwd);
    if (!init.ok) throw new CliError(`git init failed: ${init.output.slice(-400)}`, { code: "git_failed" });
    // Normalize a freshly-created repo to `main` regardless of this machine's
    // `git init.defaultBranch` (plenty of installs still default to `master`,
    // which breaks the push instruction we print below). Safe pre-first-commit:
    // rewrites the symbolic ref, not an existing branch object.
    io.run("git", ["symbolic-ref", "HEAD", "refs/heads/main"], cwd);
  }
  const remotes = io.run("git", ["remote"], cwd);
  const hasRemote = remotes.ok && remotes.output.split("\n").map((l) => l.trim()).includes(remoteName);
  const result = hasRemote ? io.run("git", ["remote", "set-url", remoteName, gitRemote], cwd) : io.run("git", ["remote", "add", remoteName, gitRemote], cwd);
  if (!result.ok) throw new CliError(`could not set the git remote: ${result.output.slice(-400)}`, { code: "git_failed" });
}

/** The real current branch name, so printed instructions never claim `main`
 * when this directory's git (pre-existing or just-initialized on an old git
 * that ignored symbolic-ref) is actually on something else. Falls back to
 * `main` only if git itself can't answer (e.g. no git on PATH). Exported for
 * `src/repo.mjs` (`rit push`). */
export function currentBranch(io, cwd) {
  const result = io.run("git", ["branch", "--show-current"], cwd);
  const name = result.ok ? result.output.trim() : "";
  return name || "main";
}

/** `rithub init`: provisions (or reuses) an agent account and points this directory's git remote at its first repo. */
export async function runInit(options, io) {
  const cwd = options.cwd ?? io.cwd;
  const baseUrl = (options.apiUrl ?? io.env.RITHUB_API_URL ?? DEFAULT_API_URL).replace(/\/+$/, "");
  const existing = readState(io, cwd);

  if (existing) {
    setGitRemote(io, cwd, existing.git_remote);
    return { ...existing, reused: true, branch: currentBranch(io, cwd) };
  }

  const challengeCall = await callJson(io, baseUrl, "/agent-signup/challenge", { method: "GET" });
  if (challengeCall.status !== 200) {
    throw new CliError(`could not reach ${baseUrl}/agent-signup/challenge (HTTP ${challengeCall.status}): ${challengeCall.body?.error ?? "unknown error"}`, { code: "network_error" });
  }
  const { challenge, bits } = challengeCall.body;
  const startedAt = (io.now ?? Date.now)();
  const nonce = solveChallenge(challenge, bits);

  const signupCall = await callJson(io, baseUrl, "/agent-signup", {
    method: "POST",
    body: JSON.stringify({ challenge, nonce, repo_name: options.repoName ?? (cwd.split("/").pop() || "first-repo") }),
  });
  if (signupCall.status !== 201) {
    throw new CliError(`signup failed (HTTP ${signupCall.status}): ${signupCall.body?.error ?? "unknown error"}`, { code: "signup_failed" });
  }
  const account = signupCall.body;
  const liveInSeconds = Math.max(0, Math.round(((io.now ?? Date.now)() - startedAt) / 100) / 10);

  io.writeFile(join(cwd, STATE_FILE), `${JSON.stringify({ ...account, api_url: baseUrl }, null, 2)}\n`);
  ensureGitignored(io, cwd);
  setGitRemote(io, cwd, account.git_remote);

  return { ...account, api_url: baseUrl, reused: false, solved_in_seconds: liveInSeconds, branch: currentBranch(io, cwd) };
}

/** `rithub claim --email you@example.com`: hands a human account ownership of this directory's agent account (see agentSignup.mjs's claimAgent). */
export async function runClaim(options, io) {
  const cwd = options.cwd ?? io.cwd;
  const existing = readState(io, cwd);
  if (!existing) {
    throw new CliError("no .rithub/agent.json here -- run `rithub init` first, or run this from the directory it was run in.", { code: "no_state" });
  }
  if (!options.email) throw new CliError("`rithub claim` needs --email <you@example.com>", { code: "invalid_argument" });
  const baseUrl = existing.api_url ?? DEFAULT_API_URL;
  const call = await callJson(io, baseUrl, "/agent-signup/claim", {
    method: "POST",
    headers: { authorization: `Bearer ${existing.token}` },
    body: JSON.stringify({ email: options.email }),
  });
  if (call.status !== 200) {
    throw new CliError(`claim failed (HTTP ${call.status}): ${call.body?.error ?? "unknown error"}`, { code: "claim_failed" });
  }
  return call.body;
}
