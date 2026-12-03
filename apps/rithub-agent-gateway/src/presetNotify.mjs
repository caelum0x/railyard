// RIT-BRD: a one-line, fire-and-forget nudge to apps/rithub-security-presets
// after an ordinary push lands cleanly through this gateway. Deliberately
// NOT awaited by the caller and NEVER throws into the push response path --
// the preset check runs its own package.json sniff + grep checks entirely
// on its own time, well after this push has already been answered, same
// "can only ever ADD something, never slow or change the real push" stance
// the rest of this gateway holds itself to.
const PRESETS_URL = (process.env.RITHUB_SECURITY_PRESETS_URL || "http://127.0.0.1:3375").replace(/\/+$/, "");

export function notifyPresetCheck({ owner, repo, token, branch }) {
  fetch(`${PRESETS_URL}/security-presets/apply`, {
    method: "POST",
    headers: { "content-type": "application/json", "user-agent": "rithub-agent-gateway/0.1" },
    body: JSON.stringify({ owner, repo, token, branch }),
    signal: AbortSignal.timeout(15_000),
  }).catch((err) => {
    console.error(`agent-gateway: preset-check nudge for ${owner}/${repo} failed (non-fatal):`, err.message);
  });
}
