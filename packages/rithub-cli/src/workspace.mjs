// Instant workspaces (RIT: Rithub instant workspaces, 2026-12-08): `rit
// clone` and `rit push` (see push-approval.mjs) are the two agent-session
// call sites named in the task. This file is the opt-in, fail-safe seam
// between them and `rit-workspaces-node` -- the N-API addon built from
// `apps/rit-workspaces/crates/rit-workspaces-node`, which calls
// `rit-workspaces-core`'s `clove-core` calls made directly in-process. It
// is loaded with `io.loadNative` (plain `require()` on the real CLI,
// `createRequire` under the hood -- see `bin/rithub.mjs`) and called
// directly: a real function call across the N-API boundary, a real
// return value or a real thrown error back. No subprocess, no `rit-
// workspace` binary, no JSON printed to stdout and parsed back out of it
// -- that was this file's own first cut (fixed 2026-12-08: a reviewer
// correctly flagged it as a CLI subprocess from Node's point of view,
// even though `rit-workspace` itself never shells out to clove's own
// CLI). See `apps/rit-workspaces/crates/rit-workspaces-node/README.md`
// for the addon's own build/test story.
//
// Fails closed to nothing: when RITHUB_WORKSPACES_ROOT isn't set, or the
// addon isn't built, `tryInstantWorkspace` returns null and the caller's
// existing plain `git clone` runs exactly as it did before this file
// existed. Only a repo/branch this host has already warmed a golden image
// for is fast; everything else still works, just not faster.

import { existsSync } from "node:fs";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";

const HERE = dirname(fileURLToPath(import.meta.url));

/** The native addon this package ships beside, when run from inside the
 * railyard monorepo (`packages/rithub-cli` -> `apps/rit-workspaces`),
 * built by `crates/rit-workspaces-node/build-node-addon.sh` (plain
 * `cargo build` plus a rename to a `.node` extension -- no `@napi-rs/cli`
 * install needed for this same-host build; see that script's own header
 * comment). A standalone npm install of `@recoder.xyz/rithub` has no
 * sibling `apps/rit-workspaces` checkout, so this is `null` there --
 * expected, not an error: the feature is a same-host optimization for
 * Rithub's own CI and agent-session hosts, not something every `rit`
 * install needs. */
function defaultAddonPath() {
  const candidates = [
    join(HERE, "..", "..", "rit-workspaces", "target", "release", "rit_workspaces_node.node"),
    join(HERE, "..", "..", "rit-workspaces", "target", "debug", "rit_workspaces_node.node"),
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

/** Loads the addon through `io.loadNative` (the real CLI's is
 * `createRequire(import.meta.url)` -- see `bin/rithub.mjs`), swallowing
 * both "doesn't exist" and "exists but failed to load" (a `.node` built
 * for a different Node ABI/platform, say) the same way a missing
 * `rit-workspace` binary used to fail closed. Returns `null`, never
 * throws. */
function addonFor(io) {
  const override = io.env.RIT_WORKSPACE_ADDON;
  const path = override ? (existsSync(override) ? override : null) : defaultAddonPath();
  if (!path) return null;
  try {
    return io.loadNative(path);
  } catch {
    return null;
  }
}

/** Runs one addon call, mapping a thrown error (a real `napi::Error` from
 * the Rust side, or any other JS exception) to the same `{ok:false,
 * error}` shape the old subprocess's JSON used to carry, parsing the
 * returned JSON string on success. Never throws. */
function callAddon(fn, ...args) {
  try {
    return { ok: true, data: JSON.parse(fn(...args)) };
  } catch (err) {
    return { ok: false, error: err?.message ?? String(err) };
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
  const addon = addonFor(io);
  if (!addon) return null;

  const checkout = checkoutPath(workspacesRoot, owner, repo);
  if (!io.exists(join(checkout, ".git"))) {
    // First time this host has seen this repo: the one real `git clone` +
    // `ensureGolden` (which warms the golden image -- the ~70s-shaped
    // cost) happen here, once, not on every session. A failure here is
    // silent to the caller: the plain clone path below still works.
    const cloneArgs = token
      ? ["-c", "credential.helper=", "-c", `http.extraHeader=Authorization: token ${token}`, "clone", cloneUrl, checkout]
      : ["clone", cloneUrl, checkout];
    const cloned = io.run("git", cloneArgs, io.cwd);
    if (!cloned.ok) return null;
    const golden = callAddon(addon.ensureGolden, checkout);
    if (!golden.ok) return null;
  }

  const ready = callAddon(addon.ready, checkout, branch);
  if (!ready.ok) return null;
  return { path: ready.data.info.path, wallMs: ready.data.wall_ms };
}

/** `rit-workspaces-node`'s `refresh` on a push to the default branch -- the
 * freshness side of the same feature, called from wherever Rithub's push
 * path already knows a push landed on the repo's default branch. Swallows
 * errors the same way: a missed refresh just means the next `ready` call
 * rebuilds inline instead of hitting an already-warm image, never a
 * broken push. */
export function refreshOnPush(io, { owner, repo }) {
  const workspacesRoot = io.env.RITHUB_WORKSPACES_ROOT;
  if (!workspacesRoot) return null;
  const addon = addonFor(io);
  if (!addon) return null;
  const checkout = checkoutPath(workspacesRoot, owner, repo);
  if (!io.exists(join(checkout, ".git"))) return null;
  return callAddon(addon.refresh, checkout);
}

export { checkoutPath };
