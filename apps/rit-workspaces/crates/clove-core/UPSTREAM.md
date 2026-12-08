# Upstream: clove-core

- Source: `github.com/pierre-borckmans/clove`
- Local reference checkout used for this copy:
  `/Users/arhansubasi/products/dev-tools/agent-ops/clove` (read-only; not edited)
- Commit: `1a22255c0b36c32afacd03404dd774818ef342c3` (2026-12-04 01:09:10 +0100,
  "Merge pull request #111 from pierre-borckmans/fix/release-sign-namespace")
- Licence: MIT (Pierre Borckmans). `LICENSE` in this directory is the exact
  upstream file, unchanged.
- Upstream crate: `crates/clove-core` out of clove's 4-crate workspace
  (`clove-core`, `clove-api`, `clove-cli`, `clove-tui`).

This is Rithub's own copy, per owner instruction 2026-12-08: clove is used
*inside* our products as our own code, never installed or shelled out to as
a command-line tool. This directory is that code, kept where it does its
job (`apps/rit-workspaces/crates/clove-core`), not in a shared `reuse/`/
`vendor/`/`third_party/` directory.

## What we kept

The whole engine: COW worktrees from a warm golden disk image, numbered
golden generations, checkpoints/rewind, trash/restore, disk usage, and the
macOS (`Asif`/`Sparse` disk-image) and Linux (`Btrfs` subvolume) storage
backends, byte-for-byte as upstream wrote them (`src/backend/`). Also kept
whole: `config.rs`/`detect.rs`/`steps.rs` (the setup-step detection and
warming that makes the golden image ready, not just checked out),
`sessions/` (per-agent log readers, used for PR/checkpoint attribution --
*not* for installing anything), `history.rs`, `patch.rs`, `prune.rs`,
`diff.rs`, `lineage.rs`, `machines.rs`, `memo.rs`, `identity.rs`,
`attention.rs`, `close.rs`, `groups.rs`, `repo_order.rs`, `stats.rs`,
`toolchains.rs`, `venv.rs`, `update.rs` (merge/rebase strategy for a golden
refresh -- unrelated to clove's own self-update), `settings.rs`, `error.rs`,
`events.rs`, `git.rs`, `layout.rs`, `clone_state.rs`, `names.rs`, `refs.rs`,
`rename.rs`, `repo.rs`, `util.rs`, `worktrees.rs`, `ops/` in full
(`create`, `deinit`, `gc`, `golden`, `inflight`, `mount`, `progress`,
`registration`, `remove`, `setup`, `status`, `teardown`), `checkpoint.rs`,
`trash.rs`, `usage.rs`, `doctor.rs` (machine/storage/repo health checks,
minus the one check below), `candidates.rs`, `preview.rs`, `procs.rs`.

`agents.rs` was kept but cut down hard (see below) -- it is not a wholesale
keep.

## What we cut, and why

All of it is desktop-app, interactive-CLI, or "teach an agent to run the
`clove` command" surface -- never reachable from this product, since
Rithub never installs or shells out to a `clove` binary:

- `agent_update.rs`, `upgrade.rs` -- clove's own self-update version check
  and the state it records. Nothing here self-updates.
- `brand.rs` -- desktop app branding strings.
- `open_with.rs` -- "open this clone in an editor," a desktop concept.
- `opencode.rs` (top-level; distinct from `sessions/mod.rs`'s own
  `pub(crate) mod` re-export list, which stayed) -- OpenCode-specific
  desktop glue.
- `service/` (`launchd.rs`, `systemd.rs`) -- installs `clove` as a
  background daemon on the user's machine. We run from inside Rithub's own
  services; nothing here installs a standalone daemon.
- `shellrc.rs` -- adds `clove` to a user's shell rc file.
- `suggest/` -- shell-command suggestion UI.
- `watch.rs` -- had zero real callers left in the crate once the above
  were cut (verified by grep for `crate::watch::`); kept-but-dead would
  have violated the no-dead-code rule, so it went too.
- `plugins/opencode.js`, `plugins/pi.js` -- editor plugin files `clove
  agents install` would have written into an editor's config directory.
- `skills/clove-tune.md` -- a markdown skill file teaching an agent to use
  the `clove` CLI's tuning commands. The exact thing we were told not to
  ship.
- `agents.rs` -- upstream's version (2095 lines) is almost entirely
  `clove agents install`/`status`/`apply`/`remove`: writing clove's own
  skill files, `CLAUDE.md`/`AGENTS.md` instruction blocks, and tool hooks
  into every coding agent's config directory, plus the `GUIDE` markdown
  that teaches an agent the `clove` command set. **Kept**: just the
  `Agent`/`AGENTS` registry (`id`, `label`, `glyph`, `sessions`) that
  `sessions/mod.rs` needs to say which coding agent a session belongs to --
  real session-attribution plumbing, not CLI-install plumbing. Cut:
  `Integration`/`Managed`/`Lookup`/`Hook`/`Snippet`, the `GUIDE`/`SKILL`/
  `TUNE_SKILL`/`OPENCODE_PLUGIN`/`PI_EXTENSION` constants, and every
  install/apply/status/remove function. `doctor.rs`'s one `agents()` check
  ("do the coding agents on this machine know about clove") was cut with
  it, since it only existed to report on that same install state.
- `spare.rs`'s `spawn_spare_fill` -- spawned `clove spare` itself
  (`crate::service::cli_exe()`, detached) to fill a spare slot in the
  background. Zero callers of its own once `clove-cli` wasn't copied in,
  and exactly the "shell out to clove's own CLI" pattern this product must
  not have; deleted outright (see `docs/clove-workspaces-bench.md`'s
  "verified by hand" section for how this one was found on a second,
  unbounded grep sweep -- the first pass's `| head -5` missed it).
- `prune.rs`'s one call to `crate::service::watches_prs()` (is clove's own
  background daemon currently live) -- replaced with a plain `false`,
  since this product never runs that daemon; `prune.rs` itself stayed
  (PR-merge checks are real, useful functionality, not CLI-install noise).
- Two of upstream's own integration tests referenced cut desktop surface:
  `tests/registry.rs` (deleted -- checks the registry against clove's
  desktop app's own files, e.g. `apps/desktop/src/lib/registry.json`,
  never copied into this product) and `tests/e2e.rs` (kept; its three
  `opencode::list_worktrees` assertions, an OpenCode-editor-integration
  check, were removed from inside its one `full_lifecycle` test -- the
  rest of that test is real end-to-end lifecycle coverage).

## What we did not attempt this pass

A deeper, function-by-function dead-code sweep of the ~11k lines inside
`backend/`, `ops/`, `checkpoint.rs`, `trash.rs`, `usage.rs`, `detect.rs`
etc. was not done: these are the actual engine, cohesively interdependent,
and upstream's own test suite (`ops/tests.rs`, `lifecycle_tests.rs`,
`sessions/tests.rs`, `suggest/tests.rs` -- cut with `suggest/`) is the
cheapest way to catch a bad cut; running it needs a `cargo test` pass this
session's Mac load (280+ during this work) made unsafe to run. Flagged in
`docs/clove-workspaces-bench.md` as the first thing to do once `cargo test`
is safe to run here.

**Update, same day, once `cargo test` ran for real** (a reviewer pass that
cleared the Mac to run it): 253 of upstream's 254 kept unit tests pass
unchanged. The one failure, `toolchains::tests::every_toolchain_is_documented`,
is a real but structural gap, not a bad cut: it reads
`<repo-root>/docs/configuration.md`, two directories up from `clove-core`
in upstream's own 4-crate workspace -- a real file there, never copied
here, since this product only took `crates/clove-core` (this file's own
subject), not upstream's top-level `docs/`. Marked `#[ignore]` with that
reason in `toolchains.rs` rather than deleted (it is a real test upstream
authored on purpose; it just has nothing valid to read in a partial
copy) -- `every_toolchain_has_a_fixture`, the test right next to it, still
runs and still catches the thing that test exists to catch (a toolchain
added to `TOOLCHAINS` without a fixture/doc line).

## `clove-api` was not copied

Upstream's `clove-api` crate (2101 lines: `ops.rs`'s progress-streaming
`OpRequest` enum for the desktop app, `commands.rs`'s plain in-process
functions, `serve.rs`/`client.rs` -- a stdio JSON-RPC transport for
"clove's desktop app on another computer" -- and `install.rs`, the desktop
installer) sits one layer above `clove-core` for the desktop app's own
needs. Its useful pattern (`commands.rs`: "plain functions ... run in
process") is exactly what `rit-workspaces-core` already does by calling
`clove-core`'s `Clove`/`ops`/`checkpoint`/`trash`/`usage` types directly --
there was nothing left in `clove-api` to copy that wasn't either the same
pattern restated for Rithub's own request shapes (simpler to write fresh in
`rit-workspaces-core`, which has far fewer operations than the desktop app
exposes) or the `serve`/`client` RPC transport we were told not to build
(a stand-in for "subprocess/HTTP wrapper around clove").

## `clove-cli`, `clove-tui`

Not copied at all. These are clove's own command-line tool and terminal UI
-- the thing this product must never install or shell out to.

## One change past a straight copy: the `test-util` feature

Added, not upstream: a `test-util` Cargo feature (`Cargo.toml`) that widens
upstream's own `#[cfg(test)]`-only plain-folder test store
(`src/backend/dir.rs`, `Backend::Dir`) to `#[cfg(any(test, feature =
"test-util"))]` and its one entry point, `dir::use_on_this_thread`, from
`pub(crate)` to `pub`. Nothing else about `dir.rs` changed -- same struct,
same thread-local flag, same no-disk-image lifecycle it already gave
upstream's own `lifecycle_tests.rs`.

Why: `rit-workspaces-core` and `rit-workspaces-node` (Rithub's own crates,
see `THIRD_PARTY.md`) are thin wrappers around this crate's `Clove` type.
Testing them for real -- not a stub -- means exercising `Clove::init`/
`new_clone`/`refresh` through a real git repo, which upstream's own
`lifecycle_tests.rs` already proved works end to end with zero disk images
via this exact store. Without `test-util`, that harness is sealed inside
this crate's own test binary and unreachable from a sibling crate's tests,
which would leave the two wrapper crates either untested or tested only
against real macOS disk images (`diskutil`/`hdiutil` -- the heavy, slow,
root-adjacent path `tests/e2e.rs` already uses, and not something to add a
second, redundant copy of for what is plumbing-level coverage).

Off by default (`test-util` is not a default feature, and nothing in this
crate's own `[dependencies]` enables it): a release build of
`rit-workspace`/`rit-workspaces-node` never links the extra `pub` surface
in. Only `[dev-dependencies]` in `rit-workspaces-core` and
`rit-workspaces-node` turn it on, and only for their own `cargo test`.
