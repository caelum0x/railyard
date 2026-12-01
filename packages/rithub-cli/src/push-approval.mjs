// Agent push approval (RIT-ACT): a push made with an agent-session token
// (`RITHUB_AGENT_SESSION_ID` set) that would be a force-push, a branch
// delete, or a push to a protected branch is held by the `rithub-approvals`
// service (apps/rithub-approvals) instead of landing directly. Human
// pushes (no session id set) are completely unaffected -- see runPush in
// src/repo.mjs and runBranchDelete in src/branch.mjs, which only call into
// this module when a session id is present.
import { CliError } from "./init.mjs";
import { apiCall } from "./http.mjs";
import { gitAuthedArgs } from "./repo.mjs";
import { resolveSession } from "./config.mjs";

/** Default protected-branch set an agent-session push is held against when
 * it isn't an explicit `--force`: the repo's own default branch plus the
 * two common defaults, so a brand-new repo is covered even before a human
 * has configured `rit branch protect` on it. Overridable per-invocation
 * (`RITHUB_PROTECTED_BRANCHES=main,release/*`) for repos with a different
 * convention -- comma-separated exact names (no globbing here; use
 * `rit branch protect` for glob-based protection at the engine level,
 * which is a separate, already-shipped feature this one layers on top of). */
export function protectedBranches(io, defaultBranch) {
  const configured = io.env.RITHUB_PROTECTED_BRANCHES;
  const set = new Set((configured ? configured.split(",") : ["main", "master"]).map((s) => s.trim()).filter(Boolean));
  if (defaultBranch) set.add(defaultBranch);
  return set;
}

async function approvalsCall(io, apiUrl, path, init, token) {
  const headers = { ...(init?.headers ?? {}), ...(token ? { authorization: `Bearer ${token}` } : {}) };
  const { status, body } = await apiCall(io, apiUrl, `/approvals/api${path}`, { ...init, headers }, undefined);
  return { status, body };
}

/** Stages the local HEAD onto `refs/pending/<id>` (an ordinary, always-
 * allowed git push -- never a bespoke transport) and registers + confirms
 * the approval. Returns the created approval record. Throws (and best-
 * effort cancels the half-made record) if the staging push itself fails. */
export async function stageHeldPush(io, { session, cwd, owner, repo, cloneUrl, branch, forced, reason, sessionId }) {
  const created = await approvalsCall(io, session.apiUrl, "/create", { method: "POST", body: JSON.stringify({ owner, repo, action: "push", branch, forced, reason, session_id: sessionId }) }, session.token);
  if (created.status !== 201) throw new CliError(`could not register the held push (HTTP ${created.status}): ${created.body?.error ?? "unknown error"}`, { code: "approval_failed" });
  const approval = created.body;

  const pushArgs = gitAuthedArgs(session.token, ["push", cloneUrl, `HEAD:${approval.pending_ref}`]);
  const pushResult = io.run("git", pushArgs, cwd);
  if (!pushResult.ok) {
    await approvalsCall(io, session.apiUrl, `/${approval.id}/cancel`, { method: "POST" }, session.token).catch(() => {});
    throw new CliError(`could not stage the held push: ${pushResult.output.slice(-500)}`, { code: "git_failed" });
  }

  const newrev = io.run("git", ["rev-parse", "HEAD"], cwd);
  const confirmed = await approvalsCall(io, session.apiUrl, `/${approval.id}/confirm`, { method: "POST", body: JSON.stringify({ newrev: newrev.ok ? newrev.output.trim() : undefined }) }, session.token);
  if (confirmed.status !== 200) throw new CliError(`staged but could not confirm the held push (HTTP ${confirmed.status}): ${confirmed.body?.error ?? "unknown error"}`, { code: "approval_failed" });
  return confirmed.body;
}

/** Registers a held branch delete -- no staging push needed, the delete
 * intent is the whole action. */
export async function stageHeldDelete(io, { session, owner, repo, branch, reason, sessionId }) {
  const created = await approvalsCall(io, session.apiUrl, "/create", { method: "POST", body: JSON.stringify({ owner, repo, action: "delete", branch, reason, session_id: sessionId }) }, session.token);
  if (created.status !== 201) throw new CliError(`could not register the held delete (HTTP ${created.status}): ${created.body?.error ?? "unknown error"}`, { code: "approval_failed" });
  return created.body;
}

export async function runPushApprove(options, io) {
  const session = requireLoggedIn(options, io);
  const { status, body } = await approvalsCall(io, session.apiUrl, `/${options.id}/approve`, { method: "POST" }, session.token);
  if (status !== 200) throw new CliError(`could not approve ${options.id} (HTTP ${status}): ${body?.error ?? "unknown error"}`, { code: "approve_failed" });
  return body;
}

export async function runPushDeny(options, io) {
  const session = requireLoggedIn(options, io);
  const { status, body } = await approvalsCall(io, session.apiUrl, `/${options.id}/deny`, { method: "POST" }, session.token);
  if (status !== 200) throw new CliError(`could not deny ${options.id} (HTTP ${status}): ${body?.error ?? "unknown error"}`, { code: "deny_failed" });
  return body;
}

export async function runPushStatus(options, io) {
  const session = requireLoggedIn(options, io);
  const { status, body } = await approvalsCall(io, session.apiUrl, `/${options.id}`, { method: "GET" }, session.token);
  if (status !== 200) throw new CliError(`could not look up ${options.id} (HTTP ${status}): ${body?.error ?? "unknown error"}`, { code: "network_error" });
  return body;
}

/** RIT-ACT gap 1 (server-side enforcement, 2026-12-01): a raw `git push`
 * made outside `rit` entirely (bypassing stageHeldPush above completely)
 * is only ever held server-side if the server already knows this exact
 * bearer token belongs to an agent session -- it has no other way to tell
 * an agent-session token apart from a human's own PAT, since both are
 * ordinary Rithub access tokens. So every `rit` command, when
 * `RITHUB_AGENT_SESSION_ID` is set, marks its own token here (idempotent,
 * cheap, best-effort -- see apps/rithub-approvals/src/agentSessionTokens.mjs
 * and apps/rithub-agent-gateway, which reads the mark this writes). Called
 * from cli.mjs's `main()` before any subcommand runs, so even a session's
 * very first action (e.g. `rit clone`) marks the token before any later
 * raw `git push` with the same credential could land unheld. Never throws
 * -- a network hiccup here must not block the command the human/agent
 * actually asked for. */
export async function markAgentSessionIfNeeded(io, options = {}) {
  const sessionId = io.env.RITHUB_AGENT_SESSION_ID;
  if (!sessionId) return;
  const session = resolveSession(io, { apiUrl: options.apiUrl });
  if (!session) return;
  try {
    await approvalsCall(io, session.apiUrl, "/agent-session/mark", { method: "POST", body: JSON.stringify({ session_id: sessionId }), signal: AbortSignal.timeout(5000) }, session.token);
  } catch {
    // best-effort -- see header comment
  }
}

export async function runPushList(options, io) {
  const session = requireLoggedIn(options, io);
  if (!options.owner || !options.repo) throw new CliError("`rit push list` needs --owner and --repo", { code: "invalid_argument" });
  const { status, body } = await approvalsCall(io, session.apiUrl, `/list?owner=${encodeURIComponent(options.owner)}&repo=${encodeURIComponent(options.repo)}${options.status ? `&status=${encodeURIComponent(options.status)}` : ""}`, { method: "GET" }, session.token);
  if (status !== 200) throw new CliError(`could not list held pushes (HTTP ${status}): ${body?.error ?? "unknown error"}`, { code: "network_error" });
  return body.approvals;
}

function requireLoggedIn(options, io) {
  const session = resolveSession(io, { apiUrl: options.apiUrl });
  if (!session) throw new CliError("not logged in -- run `rit login` first", { code: "not_logged_in" });
  return session;
}
