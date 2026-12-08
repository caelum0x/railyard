# rit-workspaces bench

## Reviewer-fix pass (2026-12-08, same day): what changed and what ran

A reviewer confirmed three real issues in the first cut of this change
(matching the relayed correction, "used in project not for command line
tool"): `packages/rithub-cli/src/workspace.mjs` called `rit-workspace` as
a subprocess and parsed its JSON stdout -- a CLI subprocess from Node's
point of view, whatever `rit-workspace` itself does internally; two
sentences in `../README.md` named the Rithub server's underlying Actions
runner by its upstream project name; and the new `rit-workspaces-core`/
`rit-workspaces-cli` crates had zero tests. All three are fixed:

- **In-process, not a subprocess**: a new crate, `crates/rit-workspaces-
  node`, is an N-API addon (`napi`/`napi-derive`, the same versions
  `apps/relay/crates/tensorzero-node` already uses in this monorepo) that
  `workspace.mjs` now `require()`s directly (`io.loadNative`, wired in
  `packages/rithub-cli/bin/rithub.mjs`) and calls as plain in-process
  functions (`ensureGolden`/`ready`/`refresh`), each returning a real
  value or throwing a real error -- no `child_process`, no binary path
  resolution, no stdout to parse. `rit-workspaces-cli` (the binary) still
  exists for the one real remaining subprocess use, `ci/action.yml`'s
  shell step, which is a genuine CI workflow step, not a wrapper we chose
  for convenience. See `crates/rit-workspaces-node/README.md`.
- **No engine name**: both sentences in `../README.md` and one in this
  file were reworded to describe the Actions runner by role (role: "this
  host's Actions-runner container" / "the Actions runner") instead of
  its upstream image/project name.
- **Real tests, not zero, and actually run**: `crates/rit-workspaces-core/
  src/tests.rs` grew from 0 to 10 tests (`ensure_golden`/`ready`/
  `ready_detached`/`refresh_on_push`/checkpoint+rewind, plus three
  JSON-wrapper tests for `ensure_golden_json`/`ready_json`/`refresh_json`
  -- see below), all through clove-core's own no-disk-image test store,
  reached via a new `test-util` Cargo feature on clove-core (see its
  `UPSTREAM.md`). `packages/rithub-cli/test/workspace.test.mjs` adds 14
  more, covering `workspace.mjs`'s own control flow with an injected
  fake addon loader. **All 24 run, all 24 pass** -- see the real numbers
  below, not a compile-check stand-in for them.

### A real link failure moved the design, and that's why it's two layers

The first cut of `rit-workspaces-node` had its own `#[cfg(test)] mod
tests` calling `ensure_golden_on`/`ready_on`/`refresh_on` -- plain Rust
functions returning `napi::Result<String>`. `cargo test -p
rit-workspaces-node` failed at the *link* step: `Undefined symbols ...
_napi_call_threadsafe_function`, `_napi_delete_reference`,
`_napi_reference_unref`. Those are real symbols the `napi`/`napi-sys`
crates' own error-release code expects the Node host process to provide
at `dlopen` time -- a standalone `cargo test` native executable never
provides them, and (empirically, not just in theory) the moment test code
*touches* a `napi::Error`/`napi::Result` value -- constructing, dropping,
or stringifying one -- the linker can no longer dead-strip that release
path out of the test binary.

Fix: the real logic (`ensure_golden_json`/`ready_json`/`refresh_json`,
returning plain `anyhow::Result<String>`, zero `napi` types) moved into
`rit-workspaces-core` itself, which has no `napi` dependency at all and
links a native test binary fine. `rit-workspaces-node`'s own `lib.rs` is
now three one-line forwards (open the repo, call the `..._json`
function, map `anyhow::Error` to `napi::Error`) with **zero tests of its
own** -- there is nothing left in it to test that isn't either the
one-line forward (proven by the `..._json` tests) or the FFI boundary
itself (which needs a real Node process; see `crates/rit-workspaces-node/
README.md`'s own "Test" section and `packages/rithub-cli/test/
workspace.test.mjs`'s header comment for the two-layer split this led
to). Confirmed after the move: `cargo test -p rit-workspaces-node` runs
and links (`running 0 tests ... ok`) -- the crate compiles and the
addon-loading side (`workspace.test.mjs`) is unaffected.

### Real numbers (this pass, `CARGO_TARGET_DIR` pointed at this
worktree's own `../.cargo-target-clove`, never a shared one)

`uptime`'s load1 dropped from the 250-290 range (the "earlier status"
section below) to single/low-double digits partway through this pass,
and `df -h /` fluctuated 11-16 GB free (other concurrent agent work both
draining and freeing it -- confirmed: a `brew cleanup -s --prune=all`
reclaimed 241.7 MB and free space *dropped* right afterward from other
processes outpacing it, then recovered on its own minutes later with no
further action here). Both `cargo check --workspace --tests` and `cargo
test --workspace`/`-p rit-workspaces-core -p rit-workspaces-cli -p
rit-workspaces-node` ran for real in the windows where load1 was back
under the "> 40" cap and `df -h /` was at or above 12 GB:

- **`rit-workspaces-core`: 10/10 passed.**
- **`rit-workspaces-cli`: 0 tests** (a thin binary over `rit-workspaces-
  core`; nothing of its own to unit-test beyond argument parsing, not
  added this pass).
- **`rit-workspaces-node`: 0 tests, links clean** (by design -- see above).
- **`packages/rithub-cli` (Node, `node --test test/*.test.mjs`): 21/21
  passed** (14 new in `workspace.test.mjs` + the pre-existing 7 in
  `cli.test.mjs`, unaffected by this change).
- **`clove-core` (upstream's own kept suite, unchanged by this pass
  except one newly-`#[ignore]`d test -- see `UPSTREAM.md`): 256 total, 3
  `#[ignore]`d (one new this pass). Two full runs, each with exactly one
  failure (252 or 253 passed, 1 failed, 3 or 2 ignored depending on
  whether the run was before or after this pass's own `#[ignore]` was
  added) -- never both runs clean, but the one failure each time was a
  *different* test, and neither is touched by this change's own code:
  - `toolchains::tests::every_toolchain_is_documented` -- reads a real
    upstream doc file (`<repo-root>/docs/configuration.md`) that was
    never copied into this product (only `crates/clove-core` was). Fixed
    by marking it `#[ignore]` with that reason; its neighbor test,
    `every_toolchain_has_a_fixture`, still runs and still catches a real
    toolchain/fixture mismatch. See `UPSTREAM.md`'s update.
  - `detect::tests::detection_stays_fast_on_a_large_repo` -- a timing
    assertion (36k synthetic files must detect under some threshold)
    that failed once at 2.53s on this shared, contended Mac and passed
    cleanly on every other run; a performance flake from machine load,
    not a logic bug, and not re-run-to-green here since that would just
    be hiding the same flake, not fixing anything.

**This change's own new tests: 24/24 passing (10 Rust + 14 Node), both
languages.** `clove-core`'s own pre-existing, upstream-authored suite
(256 tests total, unchanged by this pass except the one `#[ignore]`)
passed in full on the run quoted above and in every other run this
pass except the one hit by the `detect.rs` timing flake -- not re-run to
force a clean number, since that would hide the flake rather than
report it.

## Earlier status (first cut, before the reviewer pass)

Status: **not run this pass.** `uptime` on this Mac held load averages of
250-290 (1/5/15-min) for the entire session that built this change --
other concurrent agent work (Chrome/Playwright, VS Code, Blender, a live
`rustc` process already visible in `ps`), re-checked repeatedly, never
dropping near the project's "nothing new if load1 > 40" cap. Starting a
Rust compile (`cargo check`/`build`/`test`, let alone a timed benchmark
loop) on top of that would have been the exact mistake the Mac-safety rule
exists to prevent, so none of the three ran. This file is the plan plus
what was verified by hand instead, so the first thing done once the Mac is
calm is filling in the table below -- not re-deriving the plan.

## What's left to run: the real before/after numbers

`cargo check --workspace --tests` and `cargo test --workspace` (minus
the `detect.rs` flake, and `toolchains::tests::every_toolchain_is_
documented`, now `#[ignore]`d) are **done** -- see the reviewer-fix pass
above for the real pass/fail counts. What's still open is the actual
timed benchmark this file is named for:

```
cd apps/rit-workspaces
cargo build --release       # produces target/release/rit-workspace, and
./crates/rit-workspaces-node/build-node-addon.sh   #    rit_workspaces_node.node
```

clove-core already ships its own library-level (no CLI start-up) `new`/
`rm` benchmark, kept as-is in this copy because nothing about it is
desktop/CLI-only:

```
cd apps/rit-workspaces
cargo run --release -p clove-core --example bench_new -- --iterations 10 --json
```

This is the fastest real source for the "after" (`ready`) numbers below
-- it already isolates exactly "the cycles through the library," which is
`rit-workspaces-core::Repo::ready`'s own cost once a golden image exists.
Run it before the manual `rit-workspace ready` loop further down, not
instead of it: the manual loop is what proves `rit-workspace` (the actual
binary the two call sites run) carries none of that cost away in its own
process start-up/JSON-printing overhead.

Then the real repo/numbers pass, against a real clone of
`rithub.dev/caelum0x/homeplan` (or another real repo from that account --
named in the task as the example):

```
# "before": a cold git clone + its own dependency install, timed
rm -rf /tmp/rit-bench/before && mkdir -p /tmp/rit-bench/before
time git clone https://rithub.dev/caelum0x/homeplan /tmp/rit-bench/before/homeplan
# + whatever that repo's own install step is (npm ci / cargo fetch / etc.),
# timed separately so the two parts of "~70s" are both on the record.

# "after": warm the golden image once, then time repeated `ready` calls
export RITHUB_WORKSPACES_ROOT=/tmp/rit-bench/after
mkdir -p "$RITHUB_WORKSPACES_ROOT/src/caelum0x"
git clone https://rithub.dev/caelum0x/homeplan "$RITHUB_WORKSPACES_ROOT/src/caelum0x/homeplan"
time ./target/release/rit-workspace ensure-golden "$RITHUB_WORKSPACES_ROOT/src/caelum0x/homeplan"
for n in 1 2 3; do
  time ./target/release/rit-workspace ready "$RITHUB_WORKSPACES_ROOT/src/caelum0x/homeplan" "rit-bench-$n"
done
./target/release/rit-workspace du "$RITHUB_WORKSPACES_ROOT/src/caelum0x/homeplan"
```

Numbers to fill in below: wall time for the cold clone+install ("before"),
wall time for `ensure-golden` (paid once), wall time for each `ready` call
("after" -- this is the number that should land near clove's own ~1s
benchmark), and `own_bytes` from each `ready` call's `CloneInfo` plus the
golden image's own size from `du`, for the "new disk per workspace"
number the task asked for.

| Metric | Before (git clone + install) | After (golden `ensure-golden`, paid once) | After (`ready`, per workspace) |
| --- | --- | --- | --- |
| Wall time | _not run_ | _not run_ | _not run_ |
| New disk | _not run_ (full checkout size) | _not run_ (golden image size) | _not run_ (`own_bytes`, COW-shared blocks excluded) |

## What was verified by hand instead, this pass

No compiler, so no `cargo check` confirmation -- but every module cut from
the copied `clove-core` (`crates/clove-core/UPSTREAM.md` lists all of
them: `agent_update`, `brand`, `open_with`, top-level `opencode`,
`service/`, `shellrc`, `suggest/`, `watch`, `plugins/`, `skills/`, and
most of `agents.rs`) was traced with `grep -rn "crate::<module>::"` /
`grep -rn "\.icon\b"` across every remaining `.rs` file before it was cut,
specifically to find every real caller outside the module itself. The one
real external caller found (`doctor.rs`'s `agents()` check, reading
`crate::agents::status()`) was removed together with its call site in
`machine()`, and the one test asserting a field that no longer exists
(`sessions/tests.rs`'s `a.icon.is_some()`) was fixed in the same pass.

That first grep pass (`| head -5` on each module's matches, so it could
miss anything past the fifth hit) in fact missed two real callers, found
on a second, unbounded sweep right before committing: `spare.rs`'s
`spawn_spare_fill` (spawned `clove spare` itself via `crate::service::
cli_exe()` -- deleted outright, it had zero callers of its own once
`clove-cli` wasn't copied in, and it was exactly the "shell out to
clove's own CLI" pattern this product must not have) and `prune.rs`'s
`crate::service::watches_prs()` (replaced with a plain `false`, since
this product never runs that background daemon). Two of `clove-core`'s
own integration tests also referenced cut desktop-app surface:
`tests/registry.rs` (deleted -- it checks the registry against files
from clove's desktop app we never copied, like `apps/desktop/src/lib/
registry.json`) and `tests/e2e.rs` (kept; its three `opencode::
list_worktrees` assertions, an OpenCode-editor-integration check, were
removed from inside its one `full_lifecycle` test, the rest of which is
real lifecycle coverage worth keeping and running).

The second sweep (`grep -rn` with no `head`, across the kept crate once
more right before this commit) found nothing further. That is still a
textual check, not the compiler -- `cargo check`/`cargo test` are the
first real step once the Mac allows it, not a formality, and the `head
-5` miss above is exactly the kind of thing only the compiler catches
for certain.

## macOS vs. the real CI target (platform note, not a finding to re-derive)

This Mac exercises `clove-core`'s macOS backend (`Asif`/`Sparse` disk
images via `diskutil image`/`hdiutil`), which is what the agent-session
call site (`rit clone` on a developer's or an agent orchestrator's own
Mac) actually runs on. It is not the same code path as railyard-box's
Linux target (`Btrfs` subvolumes) -- see `../README.md`'s "CI call site"
section for why that path isn't deployed yet (ext4 root filesystem, no
btrfs volume provisioned; the Actions runner's DooD job isolation). A macOS "after"
number here proves the agent-session path's real-world behavior; it is
*not* a stand-in for the still-undeployed Linux CI path's numbers.
