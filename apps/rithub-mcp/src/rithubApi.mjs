// Thin client over the Rithub REST API (the engine behind rithub.dev).
// One function per HTTP verb; every call forwards the caller's own Rithub
// access token, so this service never holds a credential of its own.

export class ApiError extends Error {
  constructor(status, body) {
    super(typeof body === "string" ? body : body?.message || `Rithub API answered ${status}`);
    this.status = status;
    this.body = body;
  }
}

export function makeClient({ baseUrl, token, fetchImpl = fetch }) {
  const root = baseUrl.replace(/\/$/, "");
  async function call(method, path, { query, json, raw } = {}) {
    const url = new URL(root + "/api/v1" + path);
    if (query) for (const [k, v] of Object.entries(query)) if (v !== undefined && v !== null && v !== "") url.searchParams.set(k, v);
    const headers = { "User-Agent": "rithub-mcp/0.1" };
    if (token) headers.Authorization = `token ${token}`;
    if (json !== undefined) headers["Content-Type"] = "application/json";
    const res = await fetchImpl(url, { method, headers, body: json !== undefined ? JSON.stringify(json) : undefined });
    const contentType = res.headers.get("content-type") || "";
    const text = await res.text();
    const body = raw ? text : contentType.includes("application/json") && text ? JSON.parse(text) : text;
    if (!res.ok) throw new ApiError(res.status, body);
    return body;
  }
  return {
    get: (path, opts) => call("GET", path, opts),
    post: (path, json, opts) => call("POST", path, { ...opts, json }),
    put: (path, json, opts) => call("PUT", path, { ...opts, json }),
    patch: (path, json, opts) => call("PATCH", path, { ...opts, json }),
    del: (path, opts) => call("DELETE", path, opts),
    raw: (path, opts) => call("GET", path, { ...opts, raw: true }),
  };
}
