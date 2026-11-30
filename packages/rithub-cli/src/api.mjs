// `rit api <path>` -- a raw authenticated request against Rithub's own
// `/api/v1`, for anything this CLI doesn't have a dedicated command for
// yet. Same spirit as `gh api`: the path is relative to `/api/v1` unless it
// already starts with `/api/`, the saved/env token rides along
// automatically, and the response prints exactly as the server sent it
// (pretty-printed if it parses as JSON, raw otherwise) rather than being
// reshaped into this CLI's own JSON envelope.
import { CliError } from "./init.mjs";
import { resolveSession } from "./config.mjs";
import { apiCallRaw } from "./http.mjs";

export async function runApi(options, io) {
  const session = resolveSession(io, { apiUrl: options.apiUrl });
  const apiUrl = session?.apiUrl ?? (options.apiUrl ?? io.env.RITHUB_API_URL ?? "https://rithub.dev").replace(/\/+$/, "");
  if (!options.path) throw new CliError("`rit api` needs a path: `rit api <path>` (e.g. `rit api /user`)", { code: "invalid_argument" });
  const path = options.path.startsWith("/api/") ? options.path : `/api/v1${options.path.startsWith("/") ? "" : "/"}${options.path}`;

  let body;
  if (options.fields.length > 0) {
    body = JSON.stringify(Object.fromEntries(options.fields.map((f) => f.split(/=(.*)/s).slice(0, 2))));
  } else if (options.input) {
    body = options.input === "-" ? io.readFile("/dev/stdin") ?? "" : io.readFile(options.input);
    if (body === null) throw new CliError(`could not read --input ${options.input}`, { code: "invalid_argument" });
  }
  const method = options.method ?? (body ? "POST" : "GET");

  const { status, text } = await apiCallRaw(io, apiUrl, path, { method, body, headers: body ? { "content-type": "application/json" } : {}, accept: "application/json" }, session?.token);
  if (status >= 400) throw new CliError(`${method} ${path} -> HTTP ${status}: ${text.slice(0, 500)}`, { code: "http_error" });
  return { status, text };
}
