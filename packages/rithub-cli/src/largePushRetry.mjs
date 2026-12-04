// `rit push` idea 5 (plans/railyard.md "IDEAS 2026-12-04", score 1.80,
// "git push failing gateway timeout large pack"). A real production
// incident hit exactly this failure shape during this same day's RIT-LEG
// live testing: `error: RPC failed; HTTP 524 curl 22 ... send-pack:
// unexpected disconnect while reading sideband packet ... fatal: the
// remote end hung up unexpectedly` -- Cloudflare's own ~100s
// client-facing gateway timeout firing while the real origin was still
// working (not a pack-size limit specifically, but the exact failure
// shape the real search query names). The fix has 2 real, honest halves:
//
//   1. Retry first, automatically, with backoff -- a transient 524 is
//      often just that: the origin finishes the SAME work moments later,
//      only Cloudflare's own timer expired. Only a gateway-timeout-shaped
//      failure is retried; a real rejection (protected branch, auth,
//      non-fast-forward) is the same every time and retrying would just
//      waste round trips.
//   2. If retries are exhausted, suggest the real existing escape hatch
//      rather than just failing: `git-ssh.rithub.dev:2222` (ssh://,
//      bypasses Cloudflare's HTTP path entirely -- see
//      plans/railyard.md) already existed before this change but `rit
//      push` never told a caller about it.
const TIMEOUT_SIGNATURES = [
  /RPC failed; HTTP 52[234]/i,
  /unexpected disconnect while reading sideband packet/i,
  /the remote end hung up unexpectedly/i,
  /Empty reply from server/i,
  /gateway time-?out/i,
];

export function looksLikeGatewayTimeout(output) {
  const text = output || "";
  return TIMEOUT_SIGNATURES.some((re) => re.test(text));
}

export function sshFallbackCommand({ owner, repo, localBranch, targetBranch }) {
  const sshUrl = `ssh://git@git-ssh.rithub.dev:2222/${owner}/${repo}.git`;
  const refspec = targetBranch === localBranch ? localBranch : `${localBranch}:${targetBranch}`;
  return `git push ${sshUrl} ${refspec}`;
}

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

/**
 * Runs `git push` via `io.run` with real retry-with-backoff, scoped
 * strictly to gateway-timeout-shaped failures. Returns `{ ok, output,
 * attempts }`; on exhaustion of a real timeout, `output` has the SSH
 * fallback command appended as a concrete next step, not just a bare
 * failure.
 */
export async function pushWithGatewayTimeoutRetry(io, pushArgs, cwd, { owner, repo, localBranch, targetBranch, maxRetries = 2, baseDelayMs = 2000 } = {}) {
  let attempts = 0;
  for (;;) {
    attempts += 1;
    const result = io.run("git", pushArgs, cwd);
    if (result.ok) return { ...result, attempts };
    const isTimeout = looksLikeGatewayTimeout(result.output);
    if (!isTimeout || attempts > maxRetries) {
      if (isTimeout) {
        const suggestion = sshFallbackCommand({ owner, repo, localBranch, targetBranch });
        return {
          ok: false,
          attempts,
          output: `${result.output}\n\nThis looks like a gateway timeout (Cloudflare's own ~100s limit on the HTTP path), not a real rejection -- retried ${attempts - 1} more time(s) with no luck. Try the SSH path instead, which bypasses it entirely (needs an SSH key added first: \`rit key add <title> ~/.ssh/id_ed25519.pub\`):\n  ${suggestion}`,
        };
      }
      return { ...result, attempts };
    }
    await sleep(baseDelayMs * attempts); // linear backoff: 2s, 4s -- plain and predictable, maxRetries is small by default
  }
}
