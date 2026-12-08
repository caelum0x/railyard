# rit-workspaces bench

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

## What to run, once `uptime` load1 is back under ~10-15

```
cd apps/rit-workspaces
cargo check                 # 1. does the pruned clove-core + new crates compile
cargo test                  # 2. clove-core's own kept tests (lifecycle_tests,
                             #    ops/tests, sessions/tests minus the icon
                             #    assertion already fixed) + anything added
                             #    for rit-workspaces-core

cargo build --release       # 3. produces target/release/rit-workspace
```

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
(`sessions/tests.rs`'s `a.icon.is_some()`) was fixed in the same pass. This
is the right first filter for "did a deletion break a caller" but it is
not the same as the compiler actually checking it -- `cargo check` is
still the first real step once the Mac allows it, not a formality.

## macOS vs. the real CI target (platform note, not a finding to re-derive)

This Mac exercises `clove-core`'s macOS backend (`Asif`/`Sparse` disk
images via `diskutil image`/`hdiutil`), which is what the agent-session
call site (`rit clone` on a developer's or an agent orchestrator's own
Mac) actually runs on. It is not the same code path as railyard-box's
Linux target (`Btrfs` subvolumes) -- see `../README.md`'s "CI call site"
section for why that path isn't deployed yet (ext4 root filesystem, no
btrfs volume provisioned; act_runner's DooD job isolation). A macOS "after"
number here proves the agent-session path's real-world behavior; it is
*not* a stand-in for the still-undeployed Linux CI path's numbers.
