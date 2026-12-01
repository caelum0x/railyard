// Shared HTTP helpers for every gh-parity command added on top of the
// original login/clone/repo-create/push surface (src/repo.mjs, src/init.mjs
// and src/auth.mjs each keep their own small, already-tested copy of this
// rather than being refactored to import it, to avoid touching working code
// for this change -- see the CLI's README "Design notes" section).
//
// All of it talks to Rithub's own REST API at `/api/v1` with a plain
// `fetch` -- no SDK, same choice the rest of this package already made.

/** One JSON request/response round trip. Always resolves (never throws on a
 * non-2xx status) so callers can turn a specific status into a clear
 * CliError message instead of an unhandled rejection. */
export async function apiCall(io, apiUrl, path, init, token) {
  const headers = {
    accept: "application/json",
    "user-agent": "rithub-cli",
    ...(init?.body ? { "content-type": "application/json" } : {}),
    ...(token ? { authorization: `token ${token}` } : {}),
    ...(init?.headers ?? {}),
  };
  const res = await io.fetchImpl(`${apiUrl}${path}`, { ...init, headers });
  const text = await res.text();
  let body = null;
  try {
    body = text ? JSON.parse(text) : null;
  } catch {
    body = { message: text.slice(0, 300) };
  }
  return { status: res.status, body, raw: text };
}

/** Same request, but returns the raw response body as text with no JSON
 * parsing attempt -- for endpoints that answer with a diff/patch, not JSON
 * (`rit change diff`). */
export async function apiCallRaw(io, apiUrl, path, init, token) {
  // Bug found + fixed 2026-12-01: `init.headers` (e.g. runApi's
  // `content-type: application/json` for a PATCH/POST body) was built by
  // the caller but never actually merged in here, so `rit api` with
  // `--method PATCH`/`--input` sent no Content-Type at all -- confirmed
  // live against rithub.dev: the server answered a 422 "Unsupported
  // Content-Type" instead of applying the PATCH.
  const headers = {
    accept: init?.accept ?? "*/*",
    "user-agent": "rithub-cli",
    ...(token ? { authorization: `token ${token}` } : {}),
    ...(init?.headers ?? {}),
  };
  const res = await io.fetchImpl(`${apiUrl}${path}`, { ...init, headers });
  const text = await res.text();
  return { status: res.status, text };
}

/** Uploads a local file as a release asset (`POST
 * /repos/{owner}/{repo}/releases/{id}/assets`, multipart/form-data) --
 * the one command here that isn't plain JSON in, JSON out. */
export async function uploadAsset(io, apiUrl, path, token, fileBuffer, fileName) {
  const form = new FormData();
  form.append("attachment", new Blob([fileBuffer]), fileName);
  const res = await io.fetchImpl(`${apiUrl}${path}${buildQuery({ name: fileName })}`, {
    method: "POST",
    headers: { accept: "application/json", "user-agent": "rithub-cli", ...(token ? { authorization: `token ${token}` } : {}) },
    body: form,
  });
  const text = await res.text();
  let body = null;
  try {
    body = text ? JSON.parse(text) : null;
  } catch {
    body = { message: text.slice(0, 300) };
  }
  return { status: res.status, body };
}

/** `?a=b&c=d`, skipping any key whose value is `undefined`/`null`/`""` so
 * optional filters don't show up as the literal string "undefined". */
export function buildQuery(params) {
  const entries = Object.entries(params ?? {}).filter(([, v]) => v !== undefined && v !== null && v !== "");
  if (entries.length === 0) return "";
  const qs = new URLSearchParams();
  for (const [k, v] of entries) qs.set(k, String(v));
  return `?${qs.toString()}`;
}
