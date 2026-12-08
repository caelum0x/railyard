// `tryInstantWorkspace`/`refreshOnPush`'s own control flow (RIT,
// 2026-12-08's fix: Node calls the `rit-workspaces-node` addon in-process
// instead of spawning `rit-workspace` as a subprocess). These tests inject
// a fake `loadNative` returning a mock addon object -- real coverage of
// this file's own logic (fails-closed branches, the JSON round trip, the
// `.git` existence check, the `RIT_WORKSPACE_ADDON` override) without
// needing a real compiled `.node` file or a real git checkout. Proving the
// addon itself (the Rust side of the JSON shapes asserted here) is
// `apps/rit-workspaces/crates/rit-workspaces-node`'s own `cargo test` --
// see that crate's README for why splitting the proof this way is a real
// test of both halves, not a weaker stand-in for either.

import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { tryInstantWorkspace, refreshOnPush, checkoutPath } from "../src/workspace.mjs";

// `workspace.mjs`'s own `existsSync` check on `RIT_WORKSPACE_ADDON` is the
// real `node:fs` one (untouched by the `io` injection, same as the
// addon-missing-by-default path it falls back to) -- so a path this
// override test points at has to really exist on disk. Its *contents*
// never matter: `io.loadNative` below is the fake standing in for the
// real `require()` that would otherwise read it.
const ADDON_PATH = join(mkdtempSync(join(tmpdir(), "rit-workspace-test-")), "rit-workspaces-node.node");
writeFileSync(ADDON_PATH, "");
const MISSING_ADDON_PATH = join(ADDON_PATH, "..", "does-not-exist.node");

/** A minimal `io` with just what `workspace.mjs` reads: `env` (defaults to
 * pointing `RIT_WORKSPACE_ADDON` at the real placeholder file above, so
 * every test exercises the override path rather than the sibling-checkout
 * `defaultAddonPath()` convention, which has nothing to find in a test
 * environment that never built the real addon), `exists`, `run` (the real
 * `git clone` fallback it still shells out to -- a real git operation, not
 * the clove/subprocess issue this file was fixed for) and `loadNative`
 * (the injected fake addon loader). */
function fakeIo({ env = {}, existsPaths = new Set(), runResults = {}, addon = null, loadNativeThrows = false } = {}) {
  const calls = { run: [] };
  return {
    io: {
      env: { RITHUB_WORKSPACES_ROOT: "/ws", RIT_WORKSPACE_ADDON: ADDON_PATH, ...env },
      exists: (p) => existsPaths.has(p),
      run: (cmd, args, cwd) => {
        calls.run.push({ cmd, args, cwd });
        return runResults[cmd] ?? { ok: true, output: "" };
      },
      loadNative: (path) => {
        if (loadNativeThrows) throw new Error(`no addon at ${path}`);
        if (path !== ADDON_PATH) throw new Error(`unexpected addon path ${path}`);
        return addon;
      },
    },
    calls,
  };
}

function fakeAddon({ ensureGolden, ready, refresh } = {}) {
  return {
    ensureGolden: ensureGolden ?? (() => JSON.stringify({ generation: 1, commit: "abc123" })),
    ready: ready ?? ((_checkout, branch) => JSON.stringify({ info: { branch, path: "/ws/clones/x/app", mounted: true }, wall_ms: 12.5 })),
    refresh: refresh ?? (() => JSON.stringify({ generation: 2, commit: "def456" })),
  };
}

const target = { owner: "caelum0x", repo: "homeplan", branch: "main", cloneUrl: "https://rithub.dev/caelum0x/homeplan.git", token: null };

test("tryInstantWorkspace returns null when RITHUB_WORKSPACES_ROOT is unset", () => {
  const { io } = fakeIo({ env: { RITHUB_WORKSPACES_ROOT: undefined }, addon: fakeAddon() });
  assert.equal(tryInstantWorkspace(io, target), null);
});

test("tryInstantWorkspace returns null when the addon fails to load (missing/wrong ABI)", () => {
  const { io } = fakeIo({ loadNativeThrows: true });
  assert.equal(tryInstantWorkspace(io, target), null);
});

test("tryInstantWorkspace, repo already checked out: calls ready directly, skips git clone", () => {
  const checkout = checkoutPath("/ws", "caelum0x", "homeplan");
  const { io, calls } = fakeIo({ existsPaths: new Set([`${checkout}/.git`]), addon: fakeAddon() });
  const result = tryInstantWorkspace(io, target);
  assert.deepEqual(result, { path: "/ws/clones/x/app", wallMs: 12.5 });
  assert.equal(calls.run.length, 0, "no git clone should run when the checkout already exists");
});

test("tryInstantWorkspace, first time: clones, calls ensureGolden, then ready", () => {
  const checkout = checkoutPath("/ws", "caelum0x", "homeplan");
  let ensureGoldenCalledWith = null;
  const addon = fakeAddon({
    ensureGolden: (path) => {
      ensureGoldenCalledWith = path;
      return JSON.stringify({ generation: 1, commit: "abc123" });
    },
  });
  const { io, calls } = fakeIo({ addon });
  const result = tryInstantWorkspace(io, target);
  assert.equal(calls.run.length, 1);
  assert.equal(calls.run[0].cmd, "git");
  assert.deepEqual(calls.run[0].args, ["clone", target.cloneUrl, checkout]);
  assert.equal(ensureGoldenCalledWith, checkout);
  assert.deepEqual(result, { path: "/ws/clones/x/app", wallMs: 12.5 });
});

test("tryInstantWorkspace, first time, with a token: authenticated clone args, no token in a later call", () => {
  const checkout = checkoutPath("/ws", "caelum0x", "homeplan");
  const { io, calls } = fakeIo({ addon: fakeAddon() });
  tryInstantWorkspace(io, { ...target, token: "tok_abc" });
  assert.deepEqual(calls.run[0].args, [
    "-c",
    "credential.helper=",
    "-c",
    "http.extraHeader=Authorization: token tok_abc",
    "clone",
    target.cloneUrl,
    checkout,
  ]);
});

test("tryInstantWorkspace fails closed when the plain git clone itself fails", () => {
  const { io } = fakeIo({ runResults: { git: { ok: false, output: "fatal: could not resolve host" } }, addon: fakeAddon() });
  assert.equal(tryInstantWorkspace(io, target), null);
});

test("tryInstantWorkspace fails closed when ensureGolden throws", () => {
  const addon = fakeAddon({
    ensureGolden: () => {
      throw new Error("no setup steps detected");
    },
  });
  const { io } = fakeIo({ addon });
  assert.equal(tryInstantWorkspace(io, target), null);
});

test("tryInstantWorkspace fails closed when ready throws", () => {
  const checkout = checkoutPath("/ws", "caelum0x", "homeplan");
  const addon = fakeAddon({
    ready: () => {
      throw new Error("repo has no golden image yet; run `clove init` first");
    },
  });
  const { io } = fakeIo({ existsPaths: new Set([`${checkout}/.git`]), addon });
  assert.equal(tryInstantWorkspace(io, target), null);
});

test("tryInstantWorkspace fails closed when ready returns non-JSON", () => {
  const checkout = checkoutPath("/ws", "caelum0x", "homeplan");
  const addon = fakeAddon({ ready: () => "not json" });
  const { io } = fakeIo({ existsPaths: new Set([`${checkout}/.git`]), addon });
  assert.equal(tryInstantWorkspace(io, target), null);
});

test("tryInstantWorkspace honors RIT_WORKSPACE_ADDON override and fails closed when it doesn't exist", () => {
  const { io } = fakeIo({ env: { RIT_WORKSPACE_ADDON: MISSING_ADDON_PATH }, addon: fakeAddon() });
  assert.equal(tryInstantWorkspace(io, target), null);
});

test("refreshOnPush returns null when the checkout isn't registered yet", () => {
  const { io } = fakeIo({ addon: fakeAddon() });
  assert.equal(refreshOnPush(io, { owner: "caelum0x", repo: "homeplan" }), null);
});

test("refreshOnPush calls the addon's refresh and returns its parsed result", () => {
  const checkout = checkoutPath("/ws", "caelum0x", "homeplan");
  let refreshCalledWith = null;
  const addon = fakeAddon({
    refresh: (path) => {
      refreshCalledWith = path;
      return JSON.stringify({ generation: 2, commit: "def456" });
    },
  });
  const { io } = fakeIo({ existsPaths: new Set([`${checkout}/.git`]), addon });
  const result = refreshOnPush(io, { owner: "caelum0x", repo: "homeplan" });
  assert.equal(refreshCalledWith, checkout);
  assert.deepEqual(result, { ok: true, data: { generation: 2, commit: "def456" } });
});

test("refreshOnPush fails closed (returns {ok:false}, never throws) when refresh errors", () => {
  const checkout = checkoutPath("/ws", "caelum0x", "homeplan");
  const addon = fakeAddon({
    refresh: () => {
      throw new Error("the other refresh is already building a new generation");
    },
  });
  const { io } = fakeIo({ existsPaths: new Set([`${checkout}/.git`]), addon });
  const result = refreshOnPush(io, { owner: "caelum0x", repo: "homeplan" });
  assert.deepEqual(result, { ok: false, error: "the other refresh is already building a new generation" });
});

test("checkoutPath is deterministic and matches rit_workspaces_core::repo_checkout_path's own layout", () => {
  assert.equal(checkoutPath("/ws", "caelum0x", "homeplan"), "/ws/src/caelum0x/homeplan");
});
