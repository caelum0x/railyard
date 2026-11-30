// `rit status`: issues assigned to you, changes you opened, and changes
// waiting on your review, across every repo you can see -- the one gh-style
// command that is deliberately NOT scoped to a single `--repo`.
import { CliError } from "./init.mjs";
import { resolveSession } from "./config.mjs";
import { apiCall, buildQuery } from "./http.mjs";

async function search(io, apiUrl, token, params) {
  const { status, body } = await apiCall(io, apiUrl, `/api/v1/repos/issues/search${buildQuery(params)}`, { method: "GET" }, token);
  if (status !== 200) throw new CliError(`status lookup failed (HTTP ${status}): ${body?.message ?? "unknown error"}`, { code: "network_error" });
  return (body ?? []).map((i) => ({ repository: i.repository?.full_name, number: i.number, title: i.title, html_url: i.html_url }));
}

export async function runStatus(options, io) {
  const session = resolveSession(io, { apiUrl: options.apiUrl });
  if (!session) throw new CliError("not logged in -- run `rit login` first", { code: "not_logged_in" });
  const [assignedIssues, createdChanges, reviewRequested] = await Promise.all([
    search(io, session.apiUrl, session.token, { type: "issues", state: "open", assigned: true, limit: 20 }),
    search(io, session.apiUrl, session.token, { type: "pulls", state: "open", created: true, limit: 20 }),
    search(io, session.apiUrl, session.token, { type: "pulls", state: "open", review_requested: true, limit: 20 }),
  ]);
  return { username: session.username, assignedIssues, createdChanges, reviewRequested };
}
