# rit-workspaces-node

N-API bindings onto `rit-workspaces-core`, built as a `cdylib` that
`packages/rithub-cli/src/workspace.mjs` loads with `require()` and calls
directly -- in-process function calls from Node into Rust, the same way
`rit-workspaces-core` itself calls `clove-core` in-process. This crate
exists because `rit-workspaces-cli` (`rit-workspace`, a binary) cannot be
that in-process call from Node: spawning any binary and parsing its
stdout is a subprocess from the caller's point of view, no matter what
that binary does internally. See `../../README.md`'s "agent-session call
site" section for the full before/after.

## Build

```
cd apps/rit-workspaces
./crates/rit-workspaces-node/build-node-addon.sh         # release
./crates/rit-workspaces-node/build-node-addon.sh debug   # debug
```

Produces `target/<mode>/rit_workspaces_node.node`, which
`workspace.mjs`'s `defaultAddonPath()` looks for next to
`rit-workspaces-cli`'s own `target/<mode>/rit-workspace` binary. No
`@napi-rs/cli` install needed for this same-host build -- see the
script's own header comment for why a plain rename is enough. Cross-
compiling a prebuilt addon for other platforms (what a real npm
publish of this feature would need) does need that CLI; not set up
this pass, since nothing publishes this addon to npm yet (it ships
only as a sibling build artifact inside this monorepo, per
`workspace.mjs`'s own "opt-in, same-host optimization" framing).

## Test

This crate has **no `#[cfg(test)]` of its own, on purpose**: a crate that
depends on `napi` cannot link a native `cargo test` binary at all (hit
for real this pass -- `cargo test -p rit-workspaces-node` fails at the
link step, "undefined symbols" for `napi_call_threadsafe_function` and
friends, because `napi`/`napi-sys`'s module-registration code expects
those symbols from the Node host process that `dlopen`s this `cdylib`;
a standalone test executable never provides them). So this crate's own
code is three one-line forwards to `rit-workspaces-core`'s
`ensure_golden_json`/`ready_json`/`refresh_json`, plus an
`anyhow::Error -> napi::Error` conversion -- all the real logic, and all
its real `cargo test` coverage, lives in `rit-workspaces-core` (which has
no `napi` dependency and links fine):

```
cd apps/rit-workspaces
cargo test -p rit-workspaces-core
```

`packages/rithub-cli/test/workspace.test.mjs` is the complementary half:
it proves `workspace.mjs`'s own control flow (addon-missing fails closed,
addon-present calls through, a thrown error also fails closed) with an
injected fake `loadNative`, which is real coverage of that file's logic
without needing this crate actually compiled into a `.node` file first.
