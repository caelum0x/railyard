// `rit search repos <query>` / `rit search issues <query>`, against
// `/api/v1/repos/search` and `/api/v1/repos/issues/search`.
// `rit search code` has nowhere to call: Rithub has no
// code-search REST endpoint, confirmed against this server's own
// swagger.v1.json, 2026-12-01 -- only repo/issue/user/org/team search
// exist. We say so plainly instead of silently returning nothing.
import { CliError } from "./init.mjs";
import { resolveSession } from "./config.mjs";
import { apiCall, buildQuery } from "./http.mjs";

function baseApiUrl(io, options, session) {
  return session?.apiUrl ?? (options.apiUrl ?? io.env.RITHUB_API_URL ?? "https://rithub.dev").replace(/\/+$/, "");
}

export async function runSearchRepos(options, io) {
  const session = resolveSession(io, { apiUrl: options.apiUrl });
  const apiUrl = baseApiUrl(io, options, session);
  if (!options.query) throw new CliError("`rit search repos` needs a query: `rit search repos <query>`", { code: "invalid_argument" });
  const { status, body } = await apiCall(io, apiUrl, `/api/v1/repos/search${buildQuery({ q: options.query, limit: options.limit ?? 20 })}`, { method: "GET" }, session?.token);
  if (status !== 200) throw new CliError(`search failed (HTTP ${status}): ${body?.message ?? "unknown error"}`, { code: "network_error" });
  return { query: options.query, repos: (body?.data ?? []).map((r) => ({ full_name: r.full_name, description: r.description, stars: r.stars_count, html_url: r.html_url })) };
}

export async function runSearchIssues(options, io) {
  const session = resolveSession(io, { apiUrl: options.apiUrl });
  const apiUrl = baseApiUrl(io, options, session);
  if (!options.query) throw new CliError("`rit search issues` needs a query: `rit search issues <query>`", { code: "invalid_argument" });
  const path = `/api/v1/repos/issues/search${buildQuery({ q: options.query, type: options.type ?? "issues", owner: options.owner, limit: options.limit ?? 20 })}`;
  const { status, body } = await apiCall(io, apiUrl, path, { method: "GET" }, session?.token);
  if (status !== 200) throw new CliError(`search failed (HTTP ${status}): ${body?.message ?? "unknown error"}`, { code: "network_error" });
  return { query: options.query, issues: (body ?? []).map((i) => ({ repository: i.repository?.full_name, number: i.number, title: i.title, state: i.state, html_url: i.html_url })) };
}

export function runSearchCode() {
  throw new CliError(
    "code search isn't available via the Rithub API (no endpoint exists on this server, confirmed against its own swagger) -- use `rit search repos`/`rit search issues`, or the web UI's own search if the server exposes one",
    { code: "unsupported" }
  );
}
