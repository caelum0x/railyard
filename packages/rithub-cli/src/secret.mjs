// `rit secret set/list` -- repo-level Actions secrets,
// `/api/v1/repos/{owner}/{repo}/actions/secrets`. Values are write-only:
// the list endpoint (like GitHub's and every other secrets API) only ever
// returns names, never values, so there is nothing for `rit secret list`
// to leak.
import { CliError } from "./init.mjs";
import { resolveRepoArg, requireSession } from "./repo-arg.mjs";
import { apiCall } from "./http.mjs";

function secretsPath(r, suffix = "") {
  return `/api/v1/repos/${encodeURIComponent(r.owner)}/${encodeURIComponent(r.repo)}/actions/secrets${suffix}`;
}

export async function runSecretList(options, io) {
  const r = resolveRepoArg(io, options);
  requireSession(r);
  const { status, body } = await apiCall(io, r.apiUrl, secretsPath(r), { method: "GET" }, r.session.token);
  if (status !== 200) throw new CliError(`could not list secrets on ${r.owner}/${r.repo} (HTTP ${status}): ${body?.message ?? "unknown error"}`, { code: "network_error" });
  return { owner: r.owner, repo: r.repo, secrets: (body ?? []).map((s) => s.name) };
}

export async function runSecretSet(options, io) {
  const r = resolveRepoArg(io, options);
  requireSession(r);
  if (!options.name || options.value === undefined) throw new CliError("`rit secret set` needs a name and a value: `rit secret set <NAME> <value>`", { code: "invalid_argument" });
  const { status, body } = await apiCall(
    io,
    r.apiUrl,
    secretsPath(r, `/${encodeURIComponent(options.name)}`),
    { method: "PUT", body: JSON.stringify({ data: options.value }) },
    r.session.token
  );
  if (status !== 201 && status !== 204) throw new CliError(`could not set secret ${options.name} (HTTP ${status}): ${body?.message ?? "unknown error"}`, { code: "update_failed" });
  return { owner: r.owner, repo: r.repo, name: options.name, set: true };
}
