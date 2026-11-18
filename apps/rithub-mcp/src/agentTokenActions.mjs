// Shared logic behind "mint/list/revoke agent-scoped token" and
// "enable/disable the agent PR loop on a repo". Called from both the MCP
// tools (tools.mjs) and the plain REST settings endpoints (http.mjs), so
// both surfaces share one permission check and one storage path instead of
// two copies that could drift.
import { mintToken, listTokensForRepo, revokeToken, revokeAllForRepo, SCOPES } from "./agentTokens.mjs";

export class ActionError extends Error {
  constructor(message, status = 400) {
    super(message);
    this.status = status;
  }
}

async function requirePush(api, owner, repo) {
  if (!owner || !repo) throw new ActionError("owner and repo are required.", 400);
  const repoInfo = await api.get(`/repos/${owner}/${repo}`);
  if (!(repoInfo.permissions?.push || repoInfo.permissions?.admin)) {
    throw new ActionError(`You need push access to ${owner}/${repo}.`, 403);
  }
  return repoInfo;
}

export async function mintAgentToken(api, backingToken, { owner, repo, scope, ttlHours, label }) {
  if (!SCOPES.includes(scope)) throw new ActionError(`scope must be one of ${SCOPES.join(", ")}.`, 400);
  await requirePush(api, owner, repo);
  const me = await api.get("/user");
  const minted = await mintToken({
    repoOwner: owner,
    repoName: repo,
    scope,
    ttlHours: ttlHours && ttlHours > 0 ? ttlHours : 24 * 7,
    label,
    backingToken,
    mintedByLogin: me.login,
    purpose: "manual",
  });
  return { token: minted.token, id: minted.id, repo: `${owner}/${repo}`, scope, expires_at: minted.expiresAt };
}

export async function listAgentTokens(api, { owner, repo }) {
  await requirePush(api, owner, repo);
  const tokens = await listTokensForRepo(owner, repo);
  return tokens.map((t) => ({
    id: t.id,
    scope: t.scope,
    label: t.label,
    purpose: t.purpose,
    created_at: t.createdAt,
    expires_at: t.expiresAt,
    last_used_at: t.lastUsedAt,
    minted_by: t.mintedByLogin,
  }));
}

export async function revokeAgentToken(api, { id }) {
  if (!id) throw new ActionError("id is required.", 400);
  const me = await api.get("/user");
  const result = await revokeToken(id, { requireMintedByLogin: me.login });
  if (!result.revoked) {
    if (result.reason === "not_owner") throw new ActionError("Only the login that minted this token can revoke it.", 403);
    throw new ActionError("Token not found.", 404);
  }
  return { revoked: true, id };
}

export async function enableAgentOnRepo(api, backingToken, { owner, repo, scope }) {
  const resolvedScope = scope || "pr";
  if (!["pr", "full"].includes(resolvedScope)) throw new ActionError('scope must be "pr" or "full" for the agent PR loop.', 400);
  await requirePush(api, owner, repo);
  const me = await api.get("/user");
  await revokeAllForRepo(owner, repo, { purpose: "assign-to-agent" });
  const minted = await mintToken({
    repoOwner: owner,
    repoName: repo,
    scope: resolvedScope,
    ttlHours: 24 * 90,
    label: "assign-to-agent",
    backingToken,
    mintedByLogin: me.login,
    purpose: "assign-to-agent",
  });
  return {
    enabled: true,
    repo: `${owner}/${repo}`,
    scope: resolvedScope,
    token_expires_at: minted.expiresAt,
    how_to_use: `Label any open issue in ${owner}/${repo} "agent" (created automatically if missing). The agent polls every ~20s, comments when it starts, and opens a pull request that links the issue when it finishes.`,
  };
}

export async function disableAgentOnRepo(api, { owner, repo }) {
  await requirePush(api, owner, repo);
  const result = await revokeAllForRepo(owner, repo, { purpose: "assign-to-agent" });
  return { disabled: true, repo: `${owner}/${repo}`, tokens_revoked: result.revokedCount };
}
