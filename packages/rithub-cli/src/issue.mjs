// `rit issue list/create/view/close/reopen/comment/edit` -- the issue half
// of the gh-parity command set, all against
// `/api/v1/repos/{owner}/{repo}/issues`.
import { CliError } from "./init.mjs";
import { resolveRepoArg, requireSession } from "./repo-arg.mjs";
import { apiCall, buildQuery } from "./http.mjs";

function issuesPath(r, suffix = "") {
  return `/api/v1/repos/${encodeURIComponent(r.owner)}/${encodeURIComponent(r.repo)}/issues${suffix}`;
}

export async function runIssueList(options, io) {
  const r = resolveRepoArg(io, options);
  const path = issuesPath(r) + buildQuery({ state: options.state ?? "open", q: options.search, page: options.page, limit: options.limit ?? 30 });
  const { status, body } = await apiCall(io, r.apiUrl, path, { method: "GET" }, r.session?.token);
  if (status !== 200) throw new CliError(`could not list issues on ${r.owner}/${r.repo} (HTTP ${status}): ${body?.message ?? "unknown error"}`, { code: "network_error" });
  return { owner: r.owner, repo: r.repo, issues: (body ?? []).map((i) => ({ number: i.number, title: i.title, state: i.state, html_url: i.html_url })) };
}

export async function runIssueView(options, io) {
  const r = resolveRepoArg(io, options);
  const { status, body } = await apiCall(io, r.apiUrl, issuesPath(r, `/${options.number}`), { method: "GET" }, r.session?.token);
  if (status !== 200) throw new CliError(`issue #${options.number} not found on ${r.owner}/${r.repo} (HTTP ${status})`, { code: "not_found" });
  return { owner: r.owner, repo: r.repo, number: body.number, title: body.title, state: body.state, body: body.body, html_url: body.html_url };
}

export async function runIssueCreate(options, io) {
  const r = resolveRepoArg(io, options);
  requireSession(r);
  if (!options.title) throw new CliError("`rit issue create` needs --title <text>", { code: "invalid_argument" });
  const { status, body } = await apiCall(
    io,
    r.apiUrl,
    issuesPath(r),
    { method: "POST", body: JSON.stringify({ title: options.title, body: options.body ?? "" }) },
    r.session.token
  );
  if (status !== 201) throw new CliError(`could not create the issue (HTTP ${status}): ${body?.message ?? "unknown error"}`, { code: "create_failed" });
  return { owner: r.owner, repo: r.repo, number: body.number, html_url: body.html_url };
}

async function setIssueState(options, io, state) {
  const r = resolveRepoArg(io, options);
  requireSession(r);
  const { status, body } = await apiCall(io, r.apiUrl, issuesPath(r, `/${options.number}`), { method: "PATCH", body: JSON.stringify({ state }) }, r.session.token);
  // Confirmed live 2026-12-01 against this engine build: a state-only PATCH
  // on /issues/{number} answers 201, not the 200 every other issue PATCH
  // (e.g. runIssueEdit below) returns -- the state change itself lands
  // correctly either way (re-verified by re-fetching the issue), the status
  // code was just the wrong thing to gate on.
  if (status !== 200 && status !== 201) throw new CliError(`could not ${state === "closed" ? "close" : "reopen"} issue #${options.number} (HTTP ${status}): ${body?.message ?? "unknown error"}`, { code: "update_failed" });
  return { owner: r.owner, repo: r.repo, number: options.number, state: body.state };
}

export const runIssueClose = (options, io) => setIssueState(options, io, "closed");
export const runIssueReopen = (options, io) => setIssueState(options, io, "open");

export async function runIssueEdit(options, io) {
  const r = resolveRepoArg(io, options);
  requireSession(r);
  const patch = {};
  if (options.title !== undefined) patch.title = options.title;
  if (options.body !== undefined) patch.body = options.body;
  if (Object.keys(patch).length === 0) throw new CliError("`rit issue edit` needs --title and/or --body", { code: "invalid_argument" });
  const { status, body } = await apiCall(io, r.apiUrl, issuesPath(r, `/${options.number}`), { method: "PATCH", body: JSON.stringify(patch) }, r.session.token);
  if (status !== 200) throw new CliError(`could not edit issue #${options.number} (HTTP ${status}): ${body?.message ?? "unknown error"}`, { code: "update_failed" });
  return { owner: r.owner, repo: r.repo, number: options.number, title: body.title };
}

export async function runIssueComment(options, io) {
  const r = resolveRepoArg(io, options);
  requireSession(r);
  if (!options.body) throw new CliError("`rit issue comment` needs --body <text>", { code: "invalid_argument" });
  const { status, body } = await apiCall(io, r.apiUrl, issuesPath(r, `/${options.number}/comments`), { method: "POST", body: JSON.stringify({ body: options.body }) }, r.session.token);
  if (status !== 201) throw new CliError(`could not comment on issue #${options.number} (HTTP ${status}): ${body?.message ?? "unknown error"}`, { code: "create_failed" });
  return { owner: r.owner, repo: r.repo, number: options.number, id: body.id, html_url: body.html_url };
}
