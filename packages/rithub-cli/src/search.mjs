// `rit search repos <query>` / `rit search issues <query>`, against
// `/api/v1/repos/search` and `/api/v1/repos/issues/search`.
// `rit search code <query> [--repo owner/name] [--lang ext] [--page n]`
// calls `/code-search` (apps/rithub-code-search): BM25-style ranked,
// case-insensitive, multi-word-AND search of each repo's default branch,
// over the repos the caller's own token can read. `--lang` restricts to one
// language's file extensions; `--page` pages through the ranked results
// (20 per page).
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

export async function runSearchCode(options, io) {
  const session = resolveSession(io, { apiUrl: options.apiUrl });
  const apiUrl = baseApiUrl(io, options, session);
  if (!options.query || options.query.length < 2) throw new CliError("`rit search code` needs a query of 2+ characters: `rit search code <query> [--repo owner/name] [--lang ext] [--page n]`", { code: "invalid_argument" });
  const { status, body } = await apiCall(io, apiUrl, `/code-search${buildQuery({ q: options.query, repo: options.repo, lang: options.lang, page: options.page })}`, { method: "GET" }, session?.token);
  if (status === 404) throw new CliError(`repository ${options.repo} not found (or you can't read it)`, { code: "not_found" });
  if (status !== 200) throw new CliError(`code search failed (HTTP ${status}): ${body?.message ?? "unknown error"}`, { code: "network_error" });
  const limit = Number(options.limit) || 50;
  return {
    query: options.query,
    reposSearched: body.reposSearched,
    reposCapped: body.reposCapped,
    page: body.page ?? 1,
    totalHits: body.totalHits ?? (body.hits ?? []).length,
    hasMore: Boolean(body.hasMore),
    hits: (body.hits ?? []).slice(0, limit),
  };
}
