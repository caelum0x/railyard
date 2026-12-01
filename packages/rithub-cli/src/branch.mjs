// `rit branch list/delete/protect`, against
// `/api/v1/repos/{owner}/{repo}/branches` and `.../branch_protections`.
import { CliError } from "./init.mjs";
import { resolveRepoArg, requireSession } from "./repo-arg.mjs";
import { apiCall, buildQuery } from "./http.mjs";
import { stageHeldDelete } from "./push-approval.mjs";

function repoPath(r, suffix) {
  return `/api/v1/repos/${encodeURIComponent(r.owner)}/${encodeURIComponent(r.repo)}${suffix}`;
}

export async function runBranchList(options, io) {
  const r = resolveRepoArg(io, options);
  const { status, body } = await apiCall(io, r.apiUrl, repoPath(r, "/branches") + buildQuery({ page: options.page, limit: options.limit ?? 50 }), { method: "GET" }, r.session?.token);
  if (status !== 200) throw new CliError(`could not list branches on ${r.owner}/${r.repo} (HTTP ${status}): ${body?.message ?? "unknown error"}`, { code: "network_error" });
  return { owner: r.owner, repo: r.repo, branches: (body ?? []).map((b) => ({ name: b.name, protected: !!b.protected })) };
}

/** `rit branch delete`: a human delete behaves exactly as before. An
 * agent-session delete (`RITHUB_AGENT_SESSION_ID` set) is held for a
 * human to approve instead (RIT-ACT) -- see push-approval.mjs. */
export async function runBranchDelete(options, io) {
  const r = resolveRepoArg(io, options);
  requireSession(r);

  const sessionId = io.env.RITHUB_AGENT_SESSION_ID || null;
  if (sessionId) {
    const approval = await stageHeldDelete(io, { session: r.session, owner: r.owner, repo: r.repo, branch: options.name, reason: options.reason, sessionId });
    return { owner: r.owner, repo: r.repo, branch: options.name, deleted: false, held: true, approval };
  }

  const { status, body } = await apiCall(io, r.apiUrl, repoPath(r, `/branches/${encodeURIComponent(options.name)}`), { method: "DELETE" }, r.session.token);
  if (status !== 204 && status !== 200) throw new CliError(`could not delete branch ${options.name} (HTTP ${status}): ${body?.message ?? "unknown error"}`, { code: "delete_failed" });
  return { owner: r.owner, repo: r.repo, branch: options.name, deleted: true, held: false };
}

/** `rit branch protect <name|pattern> [--required-approvals <n>] [--no-force-push] [--no-delete-protected]`:
 * creates one branch protection rule (`POST .../branch_protections`).
 * Rithub matches `rule_name` against branch names as a glob, so `main` and
 * `release/*` both work as given. */
export async function runBranchProtect(options, io) {
  const r = resolveRepoArg(io, options);
  requireSession(r);
  const payload = {
    rule_name: options.name,
    required_approvals: Number(options.requiredApprovals ?? 0),
    enable_push: !!options.allowPush,
    enable_force_push: !!options.allowForcePush,
  };
  const { status, body } = await apiCall(io, r.apiUrl, repoPath(r, "/branch_protections"), { method: "POST", body: JSON.stringify(payload) }, r.session.token);
  if (status !== 201) throw new CliError(`could not protect ${options.name} (HTTP ${status}): ${body?.message ?? "unknown error"}`, { code: "create_failed" });
  return { owner: r.owner, repo: r.repo, rule: body.rule_name, required_approvals: body.required_approvals };
}
