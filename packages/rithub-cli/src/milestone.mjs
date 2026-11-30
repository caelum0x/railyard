// `rit milestone list/create`, against
// `/api/v1/repos/{owner}/{repo}/milestones`.
import { CliError } from "./init.mjs";
import { resolveRepoArg, requireSession } from "./repo-arg.mjs";
import { apiCall } from "./http.mjs";

function milestonesPath(r) {
  return `/api/v1/repos/${encodeURIComponent(r.owner)}/${encodeURIComponent(r.repo)}/milestones`;
}

export async function runMilestoneList(options, io) {
  const r = resolveRepoArg(io, options);
  const { status, body } = await apiCall(io, r.apiUrl, milestonesPath(r), { method: "GET" }, r.session?.token);
  if (status !== 200) throw new CliError(`could not list milestones on ${r.owner}/${r.repo} (HTTP ${status}): ${body?.message ?? "unknown error"}`, { code: "network_error" });
  return { owner: r.owner, repo: r.repo, milestones: (body ?? []).map((m) => ({ id: m.id, title: m.title, state: m.state, due_on: m.due_on })) };
}

export async function runMilestoneCreate(options, io) {
  const r = resolveRepoArg(io, options);
  requireSession(r);
  if (!options.title) throw new CliError("`rit milestone create` needs a title: `rit milestone create <title>`", { code: "invalid_argument" });
  const { status, body } = await apiCall(
    io,
    r.apiUrl,
    milestonesPath(r),
    { method: "POST", body: JSON.stringify({ title: options.title, description: options.description ?? "", due_on: options.due }) },
    r.session.token
  );
  if (status !== 201) throw new CliError(`could not create milestone ${options.title} (HTTP ${status}): ${body?.message ?? "unknown error"}`, { code: "create_failed" });
  return { owner: r.owner, repo: r.repo, id: body.id, title: body.title };
}
