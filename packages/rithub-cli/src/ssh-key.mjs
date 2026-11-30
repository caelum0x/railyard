// `rit key add/list` -- the account's SSH keys, `/api/v1/user/keys`.
import { readFileSync } from "node:fs";
import { CliError } from "./init.mjs";
import { resolveSession } from "./config.mjs";
import { apiCall } from "./http.mjs";

export async function runKeyList(options, io) {
  const session = resolveSession(io, { apiUrl: options.apiUrl });
  if (!session) throw new CliError("not logged in -- run `rit login` first", { code: "not_logged_in" });
  const { status, body } = await apiCall(io, session.apiUrl, "/api/v1/user/keys", { method: "GET" }, session.token);
  if (status !== 200) throw new CliError(`could not list keys (HTTP ${status}): ${body?.message ?? "unknown error"}`, { code: "network_error" });
  return { keys: (body ?? []).map((k) => ({ id: k.id, title: k.title, fingerprint: k.fingerprint, read_only: k.read_only })) };
}

/** `rit key add <title> <path-to-public-key-or-the-key-text>`. */
export async function runKeyAdd(options, io) {
  const session = resolveSession(io, { apiUrl: options.apiUrl });
  if (!session) throw new CliError("not logged in -- run `rit login` first", { code: "not_logged_in" });
  if (!options.title || !options.key) throw new CliError("`rit key add` needs a title and a key: `rit key add <title> <key-or-path>`", { code: "invalid_argument" });
  let key = options.key;
  if (key.startsWith("/") || key.startsWith("~") || key.startsWith("./")) {
    try {
      key = readFileSync(key, "utf8").trim();
    } catch {
      // not a readable path -- treat the argument as the literal key text instead
    }
  }
  const { status, body } = await apiCall(
    io,
    session.apiUrl,
    "/api/v1/user/keys",
    { method: "POST", body: JSON.stringify({ title: options.title, key, read_only: !!options.readOnly }) },
    session.token
  );
  if (status !== 201) throw new CliError(`could not add key ${options.title} (HTTP ${status}): ${body?.message ?? "unknown error"}`, { code: "create_failed" });
  return { id: body.id, title: body.title, fingerprint: body.fingerprint };
}
