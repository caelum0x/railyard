// `rit label list/create`, against `/api/v1/repos/{owner}/{repo}/labels`.
import { CliError } from "./init.mjs";
import { resolveRepoArg, requireSession } from "./repo-arg.mjs";
import { apiCall } from "./http.mjs";

function labelsPath(r) {
  return `/api/v1/repos/${encodeURIComponent(r.owner)}/${encodeURIComponent(r.repo)}/labels`;
}

export async function runLabelList(options, io) {
  const r = resolveRepoArg(io, options);
  const { status, body } = await apiCall(io, r.apiUrl, labelsPath(r), { method: "GET" }, r.session?.token);
  if (status !== 200) throw new CliError(`could not list labels on ${r.owner}/${r.repo} (HTTP ${status}): ${body?.message ?? "unknown error"}`, { code: "network_error" });
  return { owner: r.owner, repo: r.repo, labels: (body ?? []).map((l) => ({ name: l.name, color: l.color, description: l.description })) };
}

export async function runLabelCreate(options, io) {
  const r = resolveRepoArg(io, options);
  requireSession(r);
  if (!options.name) throw new CliError("`rit label create` needs a name: `rit label create <name> --color <hex>`", { code: "invalid_argument" });
  if (!options.color) throw new CliError("`rit label create` needs --color <hex> (e.g. ff0000)", { code: "invalid_argument" });
  const { status, body } = await apiCall(
    io,
    r.apiUrl,
    labelsPath(r),
    { method: "POST", body: JSON.stringify({ name: options.name, color: options.color.replace(/^#/, ""), description: options.description ?? "" }) },
    r.session.token
  );
  if (status !== 201) throw new CliError(`could not create label ${options.name} (HTTP ${status}): ${body?.message ?? "unknown error"}`, { code: "create_failed" });
  return { owner: r.owner, repo: r.repo, id: body.id, name: body.name, color: body.color };
}
