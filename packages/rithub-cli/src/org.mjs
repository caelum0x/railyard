// `rit org list/view`, `rit user view`.
import { CliError } from "./init.mjs";
import { resolveSession } from "./config.mjs";
import { apiCall } from "./http.mjs";

function baseApiUrl(io, options, session) {
  return session?.apiUrl ?? (options.apiUrl ?? io.env.RITHUB_API_URL ?? "https://rithub.dev").replace(/\/+$/, "");
}

export async function runOrgList(options, io) {
  const session = resolveSession(io, { apiUrl: options.apiUrl });
  if (!session) throw new CliError("not logged in -- run `rit login` first", { code: "not_logged_in" });
  const { status, body } = await apiCall(io, session.apiUrl, "/api/v1/user/orgs", { method: "GET" }, session.token);
  if (status !== 200) throw new CliError(`could not list organizations (HTTP ${status}): ${body?.message ?? "unknown error"}`, { code: "network_error" });
  return { orgs: (body ?? []).map((o) => ({ name: o.username ?? o.name, html_url: o.website || `${session.apiUrl}/${o.username}` })) };
}

export async function runOrgView(options, io) {
  const session = resolveSession(io, { apiUrl: options.apiUrl });
  const apiUrl = baseApiUrl(io, options, session);
  if (!options.name) throw new CliError("`rit org view` needs a name: `rit org view <org>`", { code: "invalid_argument" });
  const { status, body } = await apiCall(io, apiUrl, `/api/v1/orgs/${encodeURIComponent(options.name)}`, { method: "GET" }, session?.token);
  if (status !== 200) throw new CliError(`org ${options.name} not found (HTTP ${status})`, { code: "not_found" });
  return { name: body.username ?? body.name, description: body.description, html_url: `${apiUrl}/${body.username ?? options.name}` };
}

export async function runUserView(options, io) {
  const session = resolveSession(io, { apiUrl: options.apiUrl });
  const apiUrl = baseApiUrl(io, options, session);
  if (!options.name) throw new CliError("`rit user view` needs a username: `rit user view <username>`", { code: "invalid_argument" });
  const { status, body } = await apiCall(io, apiUrl, `/api/v1/users/${encodeURIComponent(options.name)}`, { method: "GET" }, session?.token);
  if (status !== 200) throw new CliError(`user ${options.name} not found (HTTP ${status})`, { code: "not_found" });
  return { login: body.login, full_name: body.full_name, html_url: `${apiUrl}/${body.login}` };
}
