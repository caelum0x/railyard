// `rit signup` -- the agent/CI-facing front door, no browser, no CAPTCHA,
// ever. Two shapes, same end state (a real account + a repo-scoped token
// stored in `.rithub/agent.json`, exactly like `rit init` writes today):
//
//   rit signup                     -- bare, zero-human: delegates straight
//                                      to `runInit` (proof-of-work challenge,
//                                      see pow.mjs/agentSignup.mjs). The
//                                      right default for a CI runner or an
//                                      agent with no mailbox to check.
//   rit signup --email you@x.com   -- for a caller that DOES have a real
//                                      mailbox (a human on a headless
//                                      session, or an agent acting on a
//                                      team's behalf): a one-time code is
//                                      mailed via the server's existing
//                                      mailer (apps/rithub-mcp/src/mailer.mjs),
//                                      no browser step either.
//   rit signup --verify <code>     -- completes the email path: reads the
//                                      email cached by the --email call
//                                      (.rithub/pending-signup.json) so the
//                                      caller doesn't have to repeat it,
//                                      mints the token, writes agent.json.
//
// Why not a browser device-code flow (the other shape `rit login` already
// uses for *existing* accounts, see rithub-device-auth)? That flow's
// consent screen is the engine's own real /user/login + the signup
// equivalent sits behind Cloudflare Turnstile (apps/rithub-server/custom/
// templates/user/auth/captcha.tmpl) -- reintroducing a browser here would
// reintroduce the one thing an agent can't do. The proof-of-work and
// email-code paths both stay server-API-only, so neither ever touches
// that captcha.
import { CliError, DEFAULT_API_URL, callJson, join, readState, ensureGitignored, STATE_FILE, setGitRemote, currentBranch, runInit } from "./init.mjs";

const PENDING_FILE = ".rithub/pending-signup.json";

function readPending(io, cwd) {
  const text = io.readFile(join(cwd, PENDING_FILE));
  if (!text) return null;
  try {
    const value = JSON.parse(text);
    return value?.email ? value : null;
  } catch {
    return null;
  }
}

/** `rit signup --email you@x.com`: asks the server to mail a one-time code. No account exists yet. */
export async function runSignupEmailStart(options, io) {
  const cwd = options.cwd ?? io.cwd;
  const baseUrl = (options.apiUrl ?? io.env.RITHUB_API_URL ?? DEFAULT_API_URL).replace(/\/+$/, "");
  const existing = readState(io, cwd);
  if (existing) {
    throw new CliError(`this directory is already signed up as ${existing.username} -- run \`rit whoami\`/\`rit logout\`, or run \`rit signup\` from a different directory.`, { code: "already_signed_up" });
  }
  const call = await callJson(io, baseUrl, "/agent-signup/email/start", {
    method: "POST",
    body: JSON.stringify({ email: options.email }),
  });
  if (call.status !== 202) {
    throw new CliError(`could not send a code to ${options.email} (HTTP ${call.status}): ${call.body?.error ?? "unknown error"}`, { code: "email_start_failed" });
  }
  io.writeFile(join(cwd, PENDING_FILE), `${JSON.stringify({ email: options.email, api_url: baseUrl, repo_name: options.repoName ?? null }, null, 2)}\n`);
  ensureGitignored(io, cwd);
  return { email: options.email, expires_in_seconds: call.body?.expires_in_seconds ?? 600 };
}

/** `rit signup --verify <code>`: completes a pending `--email` signup -- real account, real email, no placeholder, no later `rit claim` needed. */
export async function runSignupVerify(options, io) {
  const cwd = options.cwd ?? io.cwd;
  const pending = readPending(io, cwd);
  const email = options.email ?? pending?.email;
  if (!email) {
    throw new CliError("no pending signup here -- run `rit signup --email you@x.com` first (or pass --email again with --verify).", { code: "no_pending_signup" });
  }
  const baseUrl = (options.apiUrl ?? pending?.api_url ?? io.env.RITHUB_API_URL ?? DEFAULT_API_URL).replace(/\/+$/, "");
  const startedAt = (io.now ?? Date.now)();

  const call = await callJson(io, baseUrl, "/agent-signup/email/verify", {
    method: "POST",
    body: JSON.stringify({ email, code: options.code, repo_name: options.repoName ?? pending?.repo_name ?? (cwd.split("/").pop() || "first-repo") }),
  });
  if (call.status !== 201) {
    throw new CliError(`verification failed (HTTP ${call.status}): ${call.body?.error ?? "unknown error"}`, { code: "verify_failed" });
  }
  const account = call.body;
  const liveInSeconds = Math.max(0, Math.round(((io.now ?? Date.now)() - startedAt) / 100) / 10);

  io.writeFile(join(cwd, STATE_FILE), `${JSON.stringify({ ...account, api_url: baseUrl }, null, 2)}\n`);
  ensureGitignored(io, cwd);
  setGitRemote(io, cwd, account.git_remote);
  io.unlink?.(join(cwd, PENDING_FILE));

  return { ...account, api_url: baseUrl, reused: false, solved_in_seconds: liveInSeconds, branch: currentBranch(io, cwd) };
}

/** Entry point for `rit signup`: routes to the three shapes above based on which flags were passed. */
export async function runSignup(options, io) {
  if (options.code) return { kind: "verify", result: await runSignupVerify(options, io) };
  if (options.email) return { kind: "email-start", result: await runSignupEmailStart(options, io) };
  return { kind: "device", result: await runInit(options, io) };
}
