// `rit webhook list/create`, against `/api/v1/repos/{owner}/{repo}/hooks`.
import { CliError } from "./init.mjs";
import { resolveRepoArg, requireSession } from "./repo-arg.mjs";
import { apiCall } from "./http.mjs";

function hooksPath(r) {
  return `/api/v1/repos/${encodeURIComponent(r.owner)}/${encodeURIComponent(r.repo)}/hooks`;
}

export async function runWebhookList(options, io) {
  const r = resolveRepoArg(io, options);
  requireSession(r);
  const { status, body } = await apiCall(io, r.apiUrl, hooksPath(r), { method: "GET" }, r.session.token);
  if (status !== 200) throw new CliError(`could not list webhooks on ${r.owner}/${r.repo} (HTTP ${status}): ${body?.message ?? "unknown error"}`, { code: "network_error" });
  return { owner: r.owner, repo: r.repo, webhooks: (body ?? []).map((h) => ({ id: h.id, url: h.config?.url, events: h.events, active: h.active })) };
}

/** `rit webhook create --url <url> [--events push,issues,pull_request] [--secret <text>]`. */
export async function runWebhookCreate(options, io) {
  const r = resolveRepoArg(io, options);
  requireSession(r);
  if (!options.url) throw new CliError("`rit webhook create` needs --url <url>", { code: "invalid_argument" });
  const events = (options.events ?? "push").split(",").map((e) => e.trim()).filter(Boolean);
  const payload = {
    // "rithub" (what its own API docs list for a plain JSON webhook) is
    // rejected live with "Invalid hook type: rithub" -- confirmed
    // 2026-12-01. "gogs" is the one from the same enum that the server
    // actually accepts and sends the same JSON payload shape for.
    type: "gogs",
    active: true,
    events,
    config: { url: options.url, content_type: "json", ...(options.secret ? { secret: options.secret } : {}) },
  };
  const { status, body } = await apiCall(io, r.apiUrl, hooksPath(r), { method: "POST", body: JSON.stringify(payload) }, r.session.token);
  if (status !== 201) throw new CliError(`could not create the webhook (HTTP ${status}): ${body?.message ?? "unknown error"}`, { code: "create_failed" });
  return { owner: r.owner, repo: r.repo, id: body.id, url: options.url, events };
}
