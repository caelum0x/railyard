// Instant workspaces (RIT: Rithub instant workspaces, 2026-12-08): `rit
// clone` and `rit push`'s own fetch (see push-approval.mjs) are the two
// agent-session call sites named in the task. This file is the opt-in,
// fail-safe seam between them and `rit-workspace` -- the Rust binary in
// `apps/rit-workspaces/crates/rit-workspaces-cli`, built from clove-core
// calls made directly in that process (see that crate's own doc comment).
// This file shells out to OUR binary, never to clove's own CLI (never
// copied into this product) and never over HTTP/MCP.
//
// Fails closed to nothing: when RITHUB_WORKSPACES_ROOT isn't set, or the
// binary isn't built, `tryInstantWorkspace` returns null and the caller's
// existing plain `git clone` runs exactly as it did before this file
// existed. Only a repo/branch this host has already warmed a golden image
// for is fast; everything else still works, just not faster.

import { existsSync } from "node:fs";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";

const HERE = dirname(fileURLToPath(import.meta.url));

/** The `rit-workspace` binary this package ships beside, when run from
 * inside the railyard monorepo (`packages/rithub-cli` -> `apps/rit-workspaces`).
 * A standalone npm install of `@recoder.xyz/rithub` has no sibling
 * `apps/rit-workspaces` checkout, so this is `null` there -- expected, not
 * an error: the feature is a same-host optimization for Rithub's own CI
 * and agent-session hosts, not something every `rit` install needs. */
function defaultBinaryPath() {
  const candidates = [
    join(HERE, "..", "..", "rit-workspaces", "target", "release", "rit-workspace"),
    join(HERE, "..", "..", "rit-workspaces", "target", "debug", "rit-workspace"),
  ];
  return candidates.find((p) => existsSync(p)) ?? null;
}

/** Where this host keeps its clove-managed checkouts, one per
 * `owner/repo`, shared by every caller on the host (a CI runner's job
 * setup step and `rit clone`/`rit push` both compute the same path from
 * the same two inputs, with no coordination needed) -- matches
 * `rit_workspaces_core::repo_checkout_path`. */
function checkoutPath(workspacesRoot, owner, repo) {
  return join(workspacesRoot, "src", owner, repo);
}

function binaryFor(io) {
  const override = io.env.RIT_WORKSPACE_BIN;
  if (override) return existsSync(override) ? override : null;
  return defaultBinaryPath();
}

function runBinary(io, bin, args) {
  const result = io.run(bin, args, io.cwd);
  if (!result.ok) return { ok: false, error: result.output.slice(-2000) };
  try {
    const parsed = JSON.parse(result.output);
    return parsed.ok ? { ok: true, data: parsed.data, wallMs: parsed.wall_ms } : { ok: false, error: parsed.error };
  } catch (err) {
    return { ok: false, error: `rit-workspace printed non-JSON output: ${err.message}` };
  }
}

/** Tries the instant-workspace path for `rit clone`. Returns `null` (never
 * throws) when the feature isn't available on this host or this repo has
 * no warmed golden image yet -- the caller's normal `git clone` runs
 * either way. When it returns non-null, `path` is a ready, git-registered
 * worktree on `branch` and the caller only needs to present it at `dir`. */
export function tryInstantWorkspace(io, { owner, repo, branch, cloneUrl, token }) {
  const workspacesRoot = io.env.RITHUB_WORKSPACES_ROOT;
  if (!workspacesRoot) return null;
  const bin = binaryFor(io);
  if (!bin) return null;

  const checkout = checkoutPath(workspacesRoot, owner, repo);
  if (!io.exists(join(checkout, ".git"))) {
    // First time this host has seen this repo: the one real `git clone` +
    // `ensure-golden` (which warms the golden image -- the ~70s-shaped
    // cost) happen here, once, not on every session. A failure here is
    // silent to the caller: the plain clone path below still works.
    const cloneArgs = token
      ? ["-c", "credential.helper=", "-c", `http.extraHeader=Authorization: token ${token}`, "clone", cloneUrl, checkout]
      : ["clone", cloneUrl, checkout];
    const cloned = io.run("git", cloneArgs, io.cwd);
    if (!cloned.ok) return null;
    const golden = runBinary(io, bin, ["ensure-golden", checkout]);
    if (!golden.ok) return null;
  }

  const ready = runBinary(io, bin, ["ready", checkout, branch]);
  if (!ready.ok) return null;
  return { path: ready.data.workspace.info.path, wallMs: ready.wallMs };
}

/** `rit-workspace refresh` on a push to the default branch -- the
 * freshness side of the same feature, called from wherever Rithub's push
 * path already knows a push landed on the repo's default branch. Swallows
 * errors the same way: a missed refresh just means the next `ready` call
 * rebuilds inline instead of hitting an already-warm image, never a
 * broken push. */
export function refreshOnPush(io, { owner, repo }) {
  const workspacesRoot = io.env.RITHUB_WORKSPACES_ROOT;
  if (!workspacesRoot) return null;
  const bin = binaryFor(io);
  if (!bin) return null;
  const checkout = checkoutPath(workspacesRoot, owner, repo);
  if (!io.exists(join(checkout, ".git"))) return null;
  return runBinary(io, bin, ["refresh", checkout]);
}

export { checkoutPath };
