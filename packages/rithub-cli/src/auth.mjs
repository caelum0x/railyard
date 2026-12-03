// `rit login` / `rit logout` / `rit whoami`. 2026-12-01: Rithub now has a
// real device-authorization sign-in (apps/rithub-device-auth, see that
// app's README) -- a TTY with no `--token`/`RITHUB_TOKEN` runs the device
// flow (deviceLogin.mjs) instead of the old "paste a token" fallback.
// `--token`/`RITHUB_TOKEN` keep working unchanged (still the only path for
// a non-interactive caller -- an agent/CI session).
import { CliError, DEFAULT_API_URL } from "./init.mjs";
import { loadConfig, saveConfig, clearConfig, resolveSession } from "./config.mjs";
import { openUrl } from "./open-browser.mjs";
import { runDeviceLogin } from "./deviceLogin.mjs";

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
// `options.agent` (`rit login --agent`, 2026-12-01): tells the server this
// device sign-in is for an agent, before any token exists -- the server
// marks the resulting token agent-identity at the moment it is minted
// (apps/rithub-device-auth's handleCallback), not only if/when `rit`
// later happens to run with RITHUB_AGENT_SESSION_ID set. Every device
// sign-in defaults to agent anyway (the human opts OUT on the /device
// page) -- this flag just removes that opt-out for a scripted/CI caller
// where no human will be looking at the page at all.
export async function runLogin(options, io) {
  const apiUrl = (options.apiUrl ?? io.env.RITHUB_API_URL ?? DEFAULT_API_URL).replace(/\/+$/, "");
  let token = options.token ?? io.env.RITHUB_TOKEN;
  if (!token) {
    const settingsUrl = `${apiUrl}/user/settings/applications`;
    if (!io.isTTY) {
      throw new CliError(
        `not an interactive terminal -- pass a token instead of signing in: \`rit login --token <token>\` or \`RITHUB_TOKEN=<token> rit login\`. Get one at ${settingsUrl}.`,
        { code: "no_tty" }
      );
    }
    if (options.pasteToken) {
      // Explicit escape hatch (`rit login --paste-token`) back to the old
      // paste-a-PAT flow, kept for a box with no outbound access to the
      // device-flow endpoints or a locked-down headless display.
      const howTo = `Open ${settingsUrl}, generate a token (needs "read:user" and "write:repository" to clone/push; add "write:user" too if you want \`rit repo create\`/\`rit push\` to create repos), then paste it below.`;
      io.out(howTo);
      io.openUrl?.(settingsUrl);
      token = (await io.promptHidden("Token: ")).trim();
    } else {
      const device = await runDeviceLogin(io, apiUrl, { agent: Boolean(options.agent) });
      token = device.token;
    }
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
    const label = session.source === "env" ? "RITHUB_TOKEN" : session.source === "agent" ? "this directory's `.rithub/agent.json`" : "saved";
    throw new CliError(`the ${label} token is invalid or revoked (HTTP ${status})`, { code: "auth_failed" });
  }
  return { username: body.login, apiUrl: session.apiUrl };
}
