// `rit login`'s real browser sign-in: RFC 8628-shaped device-authorization
// flow against the new server-side route this pass adds
// (apps/rithub-device-auth, proxied at https://rithub.dev/api/rit/device/*
// and https://rithub.dev/device -- see that app's README for the server
// side). Internally the server wraps Rithub's own OAuth2 "Rit CLI"
// application (confirmed registered 2026-11-18, client_id unchanged here),
// so the token this returns is a real Rithub OAuth2 access token, not a
// classic PAT -- it works identically against `/api/v1/*` either way
// (same header shape handled by fetchUser in auth.mjs: `Authorization:
// token <value>` -- the forge engine accepts an OAuth2 access token there too).
import { CliError } from "./init.mjs";

const POLL_FLOOR_MS = 2000; // never hammer the server even if the returned interval is 0/missing

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

async function postJson(io, apiUrl, path, json) {
  const res = await io.fetchImpl(`${apiUrl}${path}`, {
    method: "POST",
    headers: { accept: "application/json", "content-type": "application/json", "user-agent": "rithub-cli" },
    body: JSON.stringify(json ?? {}),
  });
  const text = await res.text();
  let body = null;
  try {
    body = text ? JSON.parse(text) : null;
  } catch {
    body = null;
  }
  return { status: res.status, body };
}

/** Starts the device flow: prints the code + URL, best-effort opens the
 * browser, then polls until the human approves (or the code expires / is
 * denied). Returns the access token on success; throws CliError otherwise.
 * `io.sleep` is honored if a caller (tests) supplies one, so this never
 * needs a real wall-clock wait under test. */
export async function runDeviceLogin(io, apiUrl, { agent = false } = {}) {
  // RIT-ACT "enforced, not opt-in" (2026-12-01): `--agent` tells the
  // server up front this device code is for an agent, so the /device
  // page locks to that (no "this is me" checkbox to override it) --
  // the server still defaults every OTHER device code to agent too
  // (safe default), this flag only removes the human's opt-out.
  const { status, body } = await postJson(io, apiUrl, "/api/rit/device/code", agent ? { kind: "agent" } : {});
  if (status !== 200 || !body?.device_code || !body?.user_code) {
    throw new CliError(
      `could not start device sign-in against ${apiUrl} (HTTP ${status}): ${body?.message ?? "unknown error"}. Pass a token instead: \`rit login --token <token>\` (get one at ${apiUrl}/user/settings/applications).`,
      { code: "device_flow_unavailable" }
    );
  }

  const verificationUrl = body.verification_uri_complete ?? body.verification_uri;
  io.out(`First, copy your code: ${body.user_code}`);
  io.out(`Then open this URL in your browser: ${body.verification_uri}`);
  io.openUrl?.(verificationUrl); // best-effort; the code + URL above are already printed either way

  const intervalMs = Math.max(POLL_FLOOR_MS, (body.interval ?? 5) * 1000);
  const deadline = (io.now?.() ?? Date.now()) + (body.expires_in ?? 600) * 1000;
  let currentIntervalMs = intervalMs;

  while ((io.now?.() ?? Date.now()) < deadline) {
    await (io.sleep ?? sleep)(currentIntervalMs);
    const poll = await postJson(io, apiUrl, "/api/rit/device/token", { device_code: body.device_code });
    const outcome = poll.body?.error ?? (poll.status === 200 && poll.body?.access_token ? null : "unknown_error");

    if (poll.status === 200 && poll.body?.access_token) {
      return { token: poll.body.access_token, scope: poll.body.scope ?? null };
    }
    if (outcome === "authorization_pending") continue;
    if (outcome === "slow_down") {
      currentIntervalMs += 5000;
      continue;
    }
    if (outcome === "expired_token") {
      throw new CliError("the sign-in code expired before it was approved -- run `rit login` again.", { code: "device_flow_expired" });
    }
    if (outcome === "access_denied") {
      throw new CliError("sign-in was denied in the browser.", { code: "device_flow_denied" });
    }
    throw new CliError(`device sign-in failed (HTTP ${poll.status}): ${poll.body?.message ?? outcome ?? "unknown error"}`, { code: "device_flow_error" });
  }
  throw new CliError("the sign-in code expired before it was approved -- run `rit login` again.", { code: "device_flow_expired" });
}
