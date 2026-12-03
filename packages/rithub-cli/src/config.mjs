// `rit login` / `rit logout` / `rit whoami` and everything that needs a
// standing credential (`rit clone`, `rit repo create`, `rit push`) share one
// small config file instead of each re-deriving a token: ~/.config/rithub/
// config.json, written with 0600 perms (same spirit as `gh`'s own hosts.yml
// and npm's ~/.npmrc -- a plain JSON file under $HOME, not the OS keychain,
// since this has to work identically on a headless box with no keychain).
//
// `RITHUB_TOKEN` always overrides the saved file for the *token* (handy for
// CI/agents that export it rather than run `rit login` interactively), but
// never replaces the *username* unless it's the same token `rit login` saved
// -- otherwise an unrelated env token would silently resolve `rit clone
// <bare-name>` against the wrong account.
//
// Found live, 2026-12-03, walking the real first-5-minutes CLI path: `rit
// signup`/`rit init` mint a real token and save it to this *directory's*
// `.rithub/agent.json` (see init.mjs), never to this file -- so every other
// command (`search`, `status`, `evidence`, `whoami`, `clone`...) used to
// say "not logged in" right after a successful signup, with no hint that a
// working token already existed one `cat .rithub/agent.json` away. Falling
// back to that per-directory agent account below (readState) closes that
// gap: no separate `rit login --token <token>` step needed to use the
// account `signup` already minted.
import { DEFAULT_API_URL, readState } from "./init.mjs";

const CONFIG_FILE_RELATIVE = ".config/rithub/config.json";

export function configPath(io) {
  return `${io.homeDir.replace(/\/+$/, "")}/${CONFIG_FILE_RELATIVE}`;
}

export function loadConfig(io) {
  const text = io.readFile(configPath(io));
  if (!text) return null;
  try {
    const value = JSON.parse(text);
    return value && typeof value.token === "string" && typeof value.username === "string" ? value : null;
  } catch {
    return null;
  }
}

/** Saves `{ token, username, apiUrl }`, 0600 (owner read/write only -- this file holds a live access token). */
export function saveConfig(io, config) {
  io.writeFile(configPath(io), `${JSON.stringify(config, null, 2)}\n`, { mode: 0o600 });
}

export function clearConfig(io) {
  io.unlink(configPath(io));
}

/** The active session for any command that calls the Rithub API or needs to
 * know who's logged in: `null` when there's neither a `RITHUB_TOKEN`, a
 * saved `rit login` config, nor a `rit signup`/`rit init` account in this
 * directory (the caller decides whether that's fatal). Checked in that
 * order -- an explicit login always wins over an agent-signup account
 * sitting in the same directory. */
export function resolveSession(io, { apiUrl: overrideApiUrl } = {}) {
  const saved = loadConfig(io);
  const envToken = io.env.RITHUB_TOKEN;
  if (envToken) {
    const apiUrl = (overrideApiUrl ?? io.env.RITHUB_API_URL ?? saved?.apiUrl ?? DEFAULT_API_URL).replace(/\/+$/, "");
    return { token: envToken, apiUrl, username: saved?.token === envToken ? saved.username : undefined, source: "env" };
  }
  if (saved) {
    const apiUrl = (overrideApiUrl ?? io.env.RITHUB_API_URL ?? saved.apiUrl ?? DEFAULT_API_URL).replace(/\/+$/, "");
    return { token: saved.token, apiUrl, username: saved.username, source: "config" };
  }
  const agentState = readState(io, io.cwd ?? ".");
  if (agentState) {
    const apiUrl = (overrideApiUrl ?? io.env.RITHUB_API_URL ?? agentState.api_url ?? DEFAULT_API_URL).replace(/\/+$/, "");
    return { token: agentState.token, apiUrl, username: agentState.username, source: "agent" };
  }
  return null;
}
