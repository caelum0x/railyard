// Tiny read-only the engine REST helper -- just enough to know a repo's
// default branch (to build the same protected-branch set
// packages/rithub-cli/src/push-approval.mjs's `protectedBranches` already
// computes client-side: the repo default, plus main/master, plus
// RITHUB_PROTECTED_BRANCHES). Uses the SAME token presented on the raw
// git push being inspected -- if that token can't even read the repo,
// the call fails closed (falls back to just main/master, never widens
// access).
const RITHUB_BASE_URL = (process.env.RITHUB_BASE_URL || "https://rithub.dev").replace(/\/+$/, "");

export async function repoDefaultBranch({ owner, repo, token }) {
  try {
    const res = await fetch(`${RITHUB_BASE_URL}/api/v1/repos/${encodeURIComponent(owner)}/${encodeURIComponent(repo)}`, {
      headers: { authorization: `token ${token}`, "user-agent": "rithub-agent-gateway/0.1" },
      signal: AbortSignal.timeout(8000),
    });
    if (!res.ok) return null;
    const body = await res.json();
    return body?.default_branch || null;
  } catch {
    return null;
  }
}

/** Same default set as the CLI's own `protectedBranches` (push-approval.mjs):
 * the repo's default branch plus main/master, overridable with the same
 * env var name for operational parity. */
export function protectedBranches(defaultBranch) {
  const configured = process.env.RITHUB_PROTECTED_BRANCHES;
  const set = new Set((configured ? configured.split(",") : ["main", "master"]).map((s) => s.trim()).filter(Boolean));
  if (defaultBranch) set.add(defaultBranch);
  return set;
}
