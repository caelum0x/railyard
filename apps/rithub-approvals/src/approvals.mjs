// Core logic behind "a push/branch-delete held for a named human to
// approve" (RIT-ACT, plans/railyard.md queue item 3; mechanism matches
// plans/rithub-docs/architecture/00-overview.md §3 "push-approval hold
// mechanism" and §4). One service, one ledger, called from both the REST
// routes (server.mjs) and the `rit push approve|deny|status|list`/
// `rit branch delete` CLI subcommands.
import { newId, createApproval, getApproval, updateApproval, listApprovals as listApprovalsStore } from "./store.mjs";
import { resolveCallerAndRepoPerms, makeClient } from "./rithubClient.mjs";
import { landPendingPush, discardPendingRef, remoteBranchTip, remotePendingTip } from "./gitOps.mjs";

const RITHUB_BASE_URL = (process.env.RITHUB_BASE_URL || "https://rithub.dev").replace(/\/$/, "");
const ACTIONS = ["push", "delete"];

export class ApprovalError extends Error {
  constructor(message, status = 400) {
    super(message);
    this.status = status;
  }
}

function publicView(a) {
  // Never leaks a token (none are ever stored), but every other field is
  // real audit data -- who asked, who decided, what moved.
  return {
    id: a.id,
    owner: a.owner,
    repo: a.repo,
    action: a.action,
    target_ref: a.targetRef,
    pending_ref: a.pendingRef ?? null,
    forced: !!a.forced,
    oldrev: a.oldrev ?? null,
    newrev: a.newrev ?? null,
    reason: a.reason ?? null,
    session_id: a.sessionId ?? null,
    requested_by: a.requestedByLogin,
    status: a.status,
    created_at: a.createdAt,
    decided_at: a.decidedAt ?? null,
    decided_by: a.decidedByLogin ?? null,
    error: a.error ?? null,
    html_url: `${RITHUB_BASE_URL}/approvals/${a.id}`,
  };
}

/** `POST /approvals/api/create` -- called by `rit push` (action="push",
 * before it has pushed anything to the real target) or `rit branch delete`
 * (action="delete", self-contained, nothing to stage). Requires the
 * caller's token to already have push access to the repo -- an approval
 * that nobody with real access to the repo could have triggered legitimately
 * is refused outright, same authorization boundary as a direct push would
 * hit. */
export async function createPendingApproval({ token, owner, repo, action, branch, forced, reason, sessionId, newrevHint }) {
  if (!owner || !repo) throw new ApprovalError("owner and repo are required.", 400);
  if (!ACTIONS.includes(action)) throw new ApprovalError(`action must be one of ${ACTIONS.join(", ")}.`, 400);
  if (!branch) throw new ApprovalError("branch is required.", 400);
  const { login, canPush } = await resolveCallerAndRepoPerms({ baseUrl: RITHUB_BASE_URL, token, owner, repo });
  if (!login) throw new ApprovalError("could not resolve the calling token (not signed in?).", 401);
  if (!canPush) throw new ApprovalError(`${login} does not have push access to ${owner}/${repo}.`, 403);

  const id = newId();
  const targetRef = `refs/heads/${branch}`;
  const oldrev = remoteBranchTip({ baseUrl: RITHUB_BASE_URL, owner, repo, branch, token });

  if (action === "delete") {
    const record = await createApproval({
      id,
      owner,
      repo,
      action,
      targetRef,
      pendingRef: null,
      forced: false,
      oldrev,
      newrev: "0000000000000000000000000000000000000000",
      reason: reason || null,
      sessionId: sessionId || null,
      requestedByLogin: login,
      status: "pending",
      createdAt: new Date().toISOString(),
    });
    return publicView(record);
  }

  // action === "push": the CLI still needs to actually push the local
  // commits to pendingRef after this call returns -- status starts
  // "awaiting_push" and only becomes "pending" (visible to an approver)
  // once /confirm proves those objects really landed.
  const pendingRef = `refs/pending/${id}`;
  const record = await createApproval({
    id,
    owner,
    repo,
    action,
    targetRef,
    pendingRef,
    forced: !!forced,
    oldrev,
    newrev: newrevHint || null,
    reason: reason || null,
    sessionId: sessionId || null,
    requestedByLogin: login,
    status: "awaiting_push",
    createdAt: new Date().toISOString(),
  });
  return publicView(record);
}

/** `POST /approvals/api/:id/confirm` -- the CLI calls this right after it
 * has pushed the held commits to `refs/pending/<id>` on the real remote.
 * Re-checks the ref on the server itself (never trusts the client's own
 * claim of what landed) before making the approval visible to an
 * approver. */
export async function confirmPendingPush({ token, id, newrev }) {
  const record = await getApproval(id);
  if (!record) throw new ApprovalError("approval not found.", 404);
  if (record.action !== "push") throw new ApprovalError("only a push-action approval can be confirmed.", 400);
  if (record.status !== "awaiting_push") throw new ApprovalError(`approval is "${record.status}", not "awaiting_push".`, 409);
  const { login } = await resolveCallerAndRepoPerms({ baseUrl: RITHUB_BASE_URL, token, owner: record.owner, repo: record.repo });
  if (!login || login !== record.requestedByLogin) throw new ApprovalError("only the account that requested this approval can confirm it.", 403);
  const seenOnRemote = remotePendingTip({ baseUrl: RITHUB_BASE_URL, owner: record.owner, repo: record.repo, pendingRef: record.pendingRef, token });
  if (!seenOnRemote) throw new ApprovalError(`${record.pendingRef} is not on the remote yet -- push it before confirming.`, 409);
  if (newrev && seenOnRemote !== newrev) throw new ApprovalError(`the remote's ${record.pendingRef} (${seenOnRemote}) does not match the reported newrev (${newrev}).`, 409);
  const updated = await updateApproval(id, { status: "pending", newrev: seenOnRemote });
  return publicView(updated);
}

/** `POST /approvals/api/:id/cancel` -- the CLI calls this if the local
 * `git push ... refs/pending/<id>` itself failed, so a dead
 * "awaiting_push" row never lingers in the inbox a human sees. */
export async function cancelPendingApproval({ token, id }) {
  const record = await getApproval(id);
  if (!record) throw new ApprovalError("approval not found.", 404);
  if (record.status !== "awaiting_push") throw new ApprovalError(`only an "awaiting_push" approval can be cancelled (this one is "${record.status}").`, 409);
  const { login } = await resolveCallerAndRepoPerms({ baseUrl: RITHUB_BASE_URL, token, owner: record.owner, repo: record.repo });
  if (!login || login !== record.requestedByLogin) throw new ApprovalError("only the account that requested this approval can cancel it.", 403);
  const updated = await updateApproval(id, { status: "cancelled", decidedAt: new Date().toISOString(), decidedByLogin: login });
  return publicView(updated);
}

/** `POST /approvals/api/:id/approve` -- the one route that actually moves
 * a ref. The approving human's own token does the landing push (see
 * gitOps.landPendingPush); this route never substitutes a more-privileged
 * credential, so an approval can never do more than the human approving
 * it is themselves allowed to do. */
export async function approvePendingApproval({ token, id }) {
  const record = await getApproval(id);
  if (!record) throw new ApprovalError("approval not found.", 404);
  if (record.status !== "pending") throw new ApprovalError(`approval is "${record.status}", not "pending".`, 409);
  const { login, canPush } = await resolveCallerAndRepoPerms({ baseUrl: RITHUB_BASE_URL, token, owner: record.owner, repo: record.repo });
  if (!login) throw new ApprovalError("could not resolve the approving token (not signed in?).", 401);
  if (!canPush) throw new ApprovalError(`${login} does not have push/admin access to ${record.owner}/${record.repo}.`, 403);

  try {
    if (record.action === "delete") {
      const res = await fetch(`${RITHUB_BASE_URL}/api/v1/repos/${record.owner}/${record.repo}/branches/${encodeURIComponent(record.targetRef.replace(/^refs\/heads\//, ""))}`, {
        method: "DELETE",
        headers: { Authorization: `token ${token}`, "User-Agent": "rithub-approvals/0.1" },
        signal: AbortSignal.timeout(8000),
      });
      if (res.status !== 200 && res.status !== 204) throw new Error(`branch delete answered HTTP ${res.status}`);
    } else {
      landPendingPush({ baseUrl: RITHUB_BASE_URL, owner: record.owner, repo: record.repo, pendingRef: record.pendingRef, targetRef: record.targetRef, force: !!record.forced, token });
    }
  } catch (err) {
    const updated = await updateApproval(id, { error: String(err?.message || err) });
    throw new ApprovalError(`approve failed, nothing landed: ${err?.message || err}`, 502, updated);
  }

  const updated = await updateApproval(id, { status: "approved", decidedAt: new Date().toISOString(), decidedByLogin: login, error: null });
  return publicView(updated);
}

/** `POST /approvals/api/:id/deny` -- the target branch was never touched by
 * a "pending" approval, so denying it only has to clean up the staging ref
 * (push actions) or do nothing at all (delete actions, since the branch
 * was never deleted). */
export async function denyPendingApproval({ token, id }) {
  const record = await getApproval(id);
  if (!record) throw new ApprovalError("approval not found.", 404);
  if (record.status !== "pending") throw new ApprovalError(`approval is "${record.status}", not "pending".`, 409);
  const { login, canPush } = await resolveCallerAndRepoPerms({ baseUrl: RITHUB_BASE_URL, token, owner: record.owner, repo: record.repo });
  if (!login) throw new ApprovalError("could not resolve the denying token (not signed in?).", 401);
  if (!canPush) throw new ApprovalError(`${login} does not have push/admin access to ${record.owner}/${record.repo}.`, 403);

  if (record.action === "push" && record.pendingRef) {
    discardPendingRef({ baseUrl: RITHUB_BASE_URL, owner: record.owner, repo: record.repo, pendingRef: record.pendingRef, token });
  }
  const updated = await updateApproval(id, { status: "denied", decidedAt: new Date().toISOString(), decidedByLogin: login });
  return publicView(updated);
}

export async function getApprovalView({ token, id }) {
  const record = await getApproval(id);
  if (!record) throw new ApprovalError("approval not found.", 404);
  const { canPush } = await resolveCallerAndRepoPerms({ baseUrl: RITHUB_BASE_URL, token, owner: record.owner, repo: record.repo });
  if (!canPush) throw new ApprovalError("you do not have push/admin access to this approval's repo.", 403);
  return publicView(record);
}

export async function listApprovalsFor({ token, owner, repo, status }) {
  if (!owner || !repo) throw new ApprovalError("owner and repo are required.", 400);
  const { login, canPush } = await resolveCallerAndRepoPerms({ baseUrl: RITHUB_BASE_URL, token, owner, repo });
  if (!login) throw new ApprovalError("could not resolve the calling token (not signed in?).", 401);
  if (!canPush) throw new ApprovalError(`${login} does not have push/admin access to ${owner}/${repo}.`, 403);
  const rows = await listApprovalsStore({ owner, repo, status });
  return rows.map(publicView);
}

/** RIT-ACT gap 2 ("no pasted tokens"): the cross-repo "my pending
 * approvals" inbox behind the signed-in `/approvals` page -- no
 * owner/repo given, every repo the caller can push/admin is in scope.
 * `listApprovalsStore` already supports an owner/repo-less query (see
 * store.mjs); this just adds the per-repo permission filter the Bearer-
 * token, single-repo `listApprovalsFor` above gets from its caller
 * already knowing which repo they mean. Permission lookups are cached per
 * distinct owner/repo so a human with N pending approvals across 2 repos
 * costs 2 Rithub API calls, not N. */
export async function listPendingAcrossRepos({ token }) {
  const api = makeClient({ baseUrl: RITHUB_BASE_URL, token });
  const me = await api.get("/user").catch(() => null);
  if (!me?.login) throw new ApprovalError("could not resolve the calling token (not signed in?).", 401);
  const rows = await listApprovalsStore({ status: "pending" });
  const canPushCache = new Map();
  const visible = [];
  for (const row of rows) {
    const key = `${row.owner}/${row.repo}`;
    if (!canPushCache.has(key)) {
      const repoInfo = await api.get(`/repos/${row.owner}/${row.repo}`).catch(() => null);
      canPushCache.set(key, Boolean(repoInfo?.permissions?.push || repoInfo?.permissions?.admin));
    }
    if (canPushCache.get(key)) visible.push(row);
  }
  return visible.map(publicView);
}
