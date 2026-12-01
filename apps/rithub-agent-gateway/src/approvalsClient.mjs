// Loopback client for apps/rithub-approvals's own REST API -- this
// service never re-implements the approval ledger itself (one writer,
// one ledger, same lock, see that service's src/store.mjs); it just calls
// the SAME `/approvals/api/create` + `/approvals/api/:id/confirm` routes
// `rit push`'s own stageHeldPush already calls (packages/rithub-cli/src/
// push-approval.mjs), using the exact token presented on the raw git push
// this gateway is relaying -- so an approval created this way is
// indistinguishable from one `rit push` would have created itself, and
// still carries the same "never more than this human/token's own
// permissions" guarantee.
const APPROVALS_URL = (process.env.RITHUB_APPROVALS_URL || "http://127.0.0.1:3361").replace(/\/+$/, "");

async function call(path, { method = "POST", token, body } = {}) {
  const res = await fetch(`${APPROVALS_URL}${path}`, {
    method,
    headers: { "content-type": "application/json", authorization: `Bearer ${token}`, "user-agent": "rithub-agent-gateway/0.1" },
    body: body !== undefined ? JSON.stringify(body) : undefined,
    signal: AbortSignal.timeout(15_000),
  });
  const text = await res.text();
  let json = null;
  try {
    json = text ? JSON.parse(text) : null;
  } catch {
    json = { message: text.slice(0, 300) };
  }
  return { status: res.status, body: json };
}

export async function createPendingApproval({ token, owner, repo, action, branch, forced, reason, sessionId, newrevHint }) {
  return call("/approvals/api/create", { token, body: { owner, repo, action, branch, forced, reason, session_id: sessionId, newrev: newrevHint } });
}

export async function confirmPendingPush({ token, id, newrev }) {
  return call(`/approvals/api/${encodeURIComponent(id)}/confirm`, { token, body: { newrev } });
}

export async function cancelPendingApproval({ token, id }) {
  return call(`/approvals/api/${encodeURIComponent(id)}/cancel`, { token, body: {} });
}
