// `rit login` / `rit logout` / `rit whoami`. Rithub has
// no OAuth2 device-code flow -- confirmed live, 2026-11-30:
// `https://rithub.dev/login/device/code` answers a plain 404 -- so this is
// the token-paste flow the task spec calls for as the fallback: open the
// applications settings page, paste a personal access token, we validate it
// against the real account before saving anything.
import { CliError, DEFAULT_API_URL } from "./init.mjs";
import { loadConfig, saveConfig, clearConfig, resolveSession } from "./config.mjs";
import { openUrl } from "./open-browser.mjs";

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
 * later as a confusing 401/403 from `rit clone`.
 *
 * No `--token`/`RITHUB_TOKEN` given: Rithub has no OAuth2 device-code flow
 * to poll (confirmed live, 2026-11-30: `/login/device/code` is a plain
 * 404 -- a real device flow would need a server-side route that doesn't
 * exist yet, see this package's README "Server change this would need"),
 * so the closest thing to a browser sign-in is opening the token-settings
 * page for the human and reading the token back. A TTY opens the browser
 * and waits for the paste; a non-TTY caller (an agent, CI, anything piping
 * this in a harness) gets a clear, immediate, non-zero-exit error instead
 * of hanging on a prompt nobody is there to answer -- confirmed live,
 * 2026-11-30, that the old code could hang indefinitely on stdin that is
 * open but never sends data or EOF. */
export async function runLogin(options, io) {
  const apiUrl = (options.apiUrl ?? io.env.RITHUB_API_URL ?? DEFAULT_API_URL).replace(/\/+$/, "");
  let token = options.token ?? io.env.RITHUB_TOKEN;
  if (!token) {
    const settingsUrl = `${apiUrl}/user/settings/applications`;
    // write:user is not a typo for write:repository: Rithub's own
    // POST /api/v1/user/repos (used by `rit repo create` and `rit push`'s
    // auto-create) is gated on write:user, not write:repository -- confirmed
    // live, 2026-11-30, from the server's own 403 scope error. A token
    // missing it still works for `rit clone`/`rit push` to an existing repo.
    const howTo = `Open ${settingsUrl}, generate a token (needs "read:user" and "write:repository" to clone/push; add "write:user" too if you want \`rit repo create\`/\`rit push\` to create repos), then paste it below.`;
    if (!io.isTTY) {
      throw new CliError(
        `not an interactive terminal -- pass a token instead of pasting one: \`rit login --token <token>\` or \`RITHUB_TOKEN=<token> rit login\`. Get one at ${settingsUrl}.`,
        { code: "no_tty" }
      );
    }
    io.out(howTo);
    io.openUrl?.(settingsUrl); // best-effort: opens the real browser for a human at a real terminal, never blocks if there's no display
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
