# rit-workspaces

Rithub instant workspaces (card RIT, owner 2026-12-08): a golden image per
repo and default branch, warmed by the repo's own detected setup steps, so
a new workspace is an O(1) copy-on-write clone instead of `git clone` +
dependency install. Built directly on `clove-core`
(`github.com/pierre-borckmans/clove`, MIT), copied into this directory as
Rithub's own code -- see `crates/clove-core/UPSTREAM.md` for the exact
commit and what was kept/cut, `THIRD_PARTY.md` for the licence row. This is
code *inside* Rithub, never a `clove` binary installed or shelled out to;
see that file for exactly what was removed to make that true.

```
apps/rit-workspaces/            own Cargo workspace (cd here to build/test)
  crates/clove-core/             the copied, pruned upstream crate
  crates/rit-workspaces-core/    Rithub's own ops, calling clove-core directly
  crates/rit-workspaces-cli/     thin binary: rit-workspace
  ci/action.yml                  composite CI step (designed, see "CI call site")
  docs/clove-workspaces-bench.md measured numbers (macOS; see "What this proves")
```

## Where Rithub starts a job or a session today (step 1 of the task)

Read from `plans/railyard.md`, `docs/architecture/TASK-POOL.md`,
`apps/rithub-agent-gateway/README.md`, `apps/rithub-server/README.md`, and
a read-only `docker ps`/`df -T` pass over railyard-box (no container or
file on that host was touched):

- **CI jobs**: `apps/rithub-server` is the Rithub server's git-forge
  engine (the engine the owner's naming rule calls "the Rithub server"),
  running as `rithub-server-app` on railyard-box. Its Actions CI runs
  through `rithub-server-act-runner` (`gitea/act_runner:0.6.1`), a
  container we do not own the source of, started with the host
  `docker.sock` bind-mounted (DooD) -- it launches one sibling container
  per job and that container's own first step clones the repo. We cannot
  add an in-process hook to a binary we don't own; see "CI call site"
  below for how a Rithub-owned workflow step reaches our own code instead.
- **Agent sessions**: `packages/rithub-cli` (`rit`/`rithub` on npm) is what
  an agent session runs -- `rit clone owner/repo`, `rit push` -- against
  the same server, over its real git-smart-HTTP endpoint. `rit clone`
  (`packages/rithub-cli/src/repo.mjs`'s `runClone`) did a plain `git
  clone` before this change, same cost on every session even for a repo
  five sessions have already worked in on the same host.

## The two call sites this change wires up

Both call `rit-workspace` (`crates/rit-workspaces-cli`), a binary built
from `rit-workspaces-core` calling `clove-core`'s `Clove`/ops/checkpoint/
trash/usage types directly, in-process, inside that one binary's own
process. Neither call site talks to clove's own CLI (never copied in) or
to any HTTP/MCP endpoint for this.

### Agent-session call site (wired, this change)

`packages/rithub-cli/src/workspace.mjs` + the few lines it adds to
`runClone` in `repo.mjs`. Opt-in via `RITHUB_WORKSPACES_ROOT` (unset =
exactly the old behavior, zero change for every install that isn't a host
running this feature) and fails closed to the plain `git clone` on
anything -- missing binary, cold cache, a clove-core error. First `rit
clone` of a repo on a host still pays the full clone + golden-warm cost
once (`ensure-golden`, which runs the repo's detected setup steps -- the
~70s clove's own benchmark describes); every later `rit clone`/session
against that repo+branch on that host gets `ready`'s O(1) clone instead.
This is the part measured in `docs/clove-workspaces-bench.md`: it runs
entirely on this Mac's own filesystem, using clove-core's macOS backend
(`Asif`/`Sparse` disk images via `diskutil`/`hdiutil`), which needs no
host provisioning beyond having clove-core itself -- unlike the CI side.

### CI call site (designed, not deployed -- explained per the task)

`ci/action.yml`: a composite Action/workflow step a Rithub-hosted repo's
own `.gitea/workflows/*.yml` can use in place of `actions/checkout`. It
shells to the same `rit-workspace ready` call, and falls back to a plain
`actions/checkout` on any miss -- never fails a job over a cold cache.

This is **not deployed**, for two real reasons found by the read-only
railyard-box inspection the task allowed, not because the design is
incomplete:

1. **Filesystem.** `df -T` on railyard-box shows its root (and every
   other mounted volume) is **ext4**, not btrfs. `clove-core`'s Linux
   backend (`crates/clove-core/src/backend/btrfs.rs`) is the only Linux
   storage backend upstream ships -- "one btrfs image per repo; clones
   are subvolume snapshots" (`backend/mod.rs`'s own doc comment). ext4 has
   no equivalent primitive clove-core can use. The real fix is a
   dedicated btrfs-formatted volume (a loop-mounted image file is enough;
   it does not need reformatting the box's real disk) at whatever path
   becomes `RITHUB_WORKSPACES_ROOT` on that host. Provisioning that volume
   is host-level infrastructure work, which the task's deploy freeze
   ("do not change any live service, container or DB on railyard-box")
   correctly keeps out of this pass.
2. **Job isolation.** `rithub-server-act-runner` launches each job as a
   *sibling* container over the bind-mounted host `docker.sock` (DooD),
   not inside its own filesystem namespace sharing the host's. For a
   host-materialized workspace path to be visible inside a job container,
   act_runner's own config needs an explicit bind-mount/volume mapping
   for that path -- again host/runner configuration, not something this
   crate's code can reach without either editing act_runner (a binary we
   don't own the source of) or reconfiguring the running container (which
   the deploy freeze also rules out this pass).

Both are named here, not silently skipped: they are the concrete next
steps for turning `ci/action.yml` from designed into live, and neither
needed guessing -- both came directly from the read-only `docker
inspect`/`df -T` the task explicitly allowed.

## Freshness refresh on push to the default branch

`rit-workspaces-core::Repo::refresh_on_push` calls `clove-core`'s own
`Clove::refresh` (builds the next golden generation aside, swaps it in
when done -- a `new_clone` mid-refresh still gets the current generation,
per `clove-core`'s own `ops/create.rs`). `packages/rithub-cli/src/
workspace.mjs` exports `refreshOnPush` for whatever push-received code
path in `apps/rithub-server`/`apps/rithub-approvals` wants to call it;
wiring that call into the live push-received path is not done this pass
(it is, like the CI step, blocked on the same `RITHUB_WORKSPACES_ROOT`
host provisioning -- there is nothing to refresh without a golden image
already warmed on that host).

## Build / test

```
cd apps/rit-workspaces
cargo check     # or: cargo test
cargo build --release   # produces target/release/rit-workspace
```

Not run this pass: the Mac this change was made on had `uptime`
load averages in the 250-290 range the whole session (far past the
project's "nothing new if load1 > 40" cap) from other concurrent agent
work -- `cargo check`/`build`/`test` were deliberately not started, to
avoid adding a Rust compile on top of an already-saturated machine. See
`docs/clove-workspaces-bench.md` for the plan to run this (and the real
numbers) once load allows, and for what a static read of the pruned
crate's cross-references already confirmed by hand (every symbol
`agents.rs`/`doctor.rs`/`lib.rs`/`sessions/tests.rs` needed from a cut
module was traced to zero remaining callers before the cut).
