// `rit login` / `rit logout` / `rit whoami`. Rithub (Gitea underneath) has
// no OAuth2 device-code flow -- confirmed live, 2026-11-30:
// `https://rithub.dev/login/device/code` answers a plain 404 -- so this is
// the token-paste flow the task spec calls for as the fallback: open the
// applications settings page, paste a personal access token, we validate it
// against the real account before saving anything.
import { CliError, DEFAULT_API_URL } from "./init.mjs";
import { loadConfig, saveConfig, clearConfig, resolveSession } from "./config.mjs";

async function fetchUser(io, apiUrl, token) {
  const res = await io.fetchImpl(`${apiUrl}/api/v1/user`, {
    headers: { accept: "application/json", authorization: `token ${token}`, "user-agent": "rithub-cli" },
  });
  const text = await res.text();
  let body = null;
  try {
    body = text ? JSON.parse(text) : null;
  } catch {
    body = null;
  }
  return { status: res.status, body };
}

/** `rit login [--token <token>] [--api-url <url>]`: validates a token against
 * the real account (GET /api/v1/user) before saving it, so a typo or a
 * token missing `read:user` scope fails loudly here instead of surfacing
 * later as a confusing 401/403 from `rit clone`. */
export async function runLogin(options, io) {
  const apiUrl = (options.apiUrl ?? io.env.RITHUB_API_URL ?? DEFAULT_API_URL).replace(/\/+$/, "");
  let token = options.token ?? io.env.RITHUB_TOKEN;
  if (!token) {
    // write:user is not a typo for write:repository: Gitea's own
    // POST /api/v1/user/repos (used by `rit repo create` and `rit push`'s
    // auto-create) is gated on write:user, not write:repository -- confirmed
    // live, 2026-11-30, from the server's own 403 scope error. A token
    // missing it still works for `rit clone`/`rit push` to an existing repo.
    io.out(`Open ${apiUrl}/user/settings/applications, generate a token (needs "read:user" and "write:repository" to clone/push; add "write:user" too if you want \`rit repo create\`/\`rit push\` to create repos), then paste it below.`);
    token = (await io.promptHidden("Token: ")).trim();
  }
  token = token.trim();
  if (!token) throw new CliError("no token given", { code: "invalid_argument" });

  const { status, body } = await fetchUser(io, apiUrl, token);
  if (status !== 200 || !body?.login) {
    const reason = body?.message ?? (status === 0 ? "could not reach the server" : `HTTP ${status}`);
    throw new CliError(`that token did not work against ${apiUrl} (${reason})`, { code: "auth_failed" });
  }

  saveConfig(io, { token, username: body.login, apiUrl });
  return { username: body.login, apiUrl };
}

/** `rit logout`: deletes the saved config. Does not revoke the token on the
 * server (Rithub has no "revoke this specific token" self-service route
 * surfaced here) -- revoke it at `/user/settings/applications` if needed. */
export async function runLogout(_options, io) {
  const existing = loadConfig(io);
  clearConfig(io);
  return { loggedOut: true, username: existing?.username };
}

/** `rit whoami`: re-checks the saved/env token is still live, rather than
 * just echoing the cached username. */
export async function runWhoami(_options, io) {
  const session = resolveSession(io);
  if (!session) throw new CliError("not logged in -- run `rit login`", { code: "not_logged_in" });
  const { status, body } = await fetchUser(io, session.apiUrl, session.token);
  if (status !== 200 || !body?.login) {
    throw new CliError(`the ${session.source === "env" ? "RITHUB_TOKEN" : "saved"} token is invalid or revoked (HTTP ${status})`, { code: "auth_failed" });
  }
  return { username: body.login, apiUrl: session.apiUrl };
}
