//! Rithub instant workspaces.
//!
//! One golden image per repo and default branch, warmed by the repo's own
//! detected setup steps (clove-core's `detect`/`steps`, unchanged). A
//! workspace is an O(1) copy-on-write clone of that image: `new(branch)`
//! returns a ready, git-registered, already-set-up worktree instead of a
//! `git clone` + dependency install.
//!
//! This crate calls `clove-core`'s own `Clove`/ops/checkpoint/trash/usage
//! API directly -- in-process function calls, not a subprocess or HTTP/MCP
//! wrapper around clove's own CLI (`clove-cli`, which was never copied into
//! this product; see `../clove-core/UPSTREAM.md`). The two real callers are
//! `rit-workspaces-cli` (a thin binary this crate's own callers invoke:
//! a Rithub CI workflow step, and `rit clone`/`rit push` in
//! `packages/rithub-cli`) and, longer term, any Rithub-owned Rust service
//! that can link this crate directly.

use anyhow::{Context, Result};
use clove_core::{
    CheckpointInfo, CloneInfo, GoldenMeta, NewOptions, RemoveOptions, RepoUsage, Restored,
    RewindOptions, Rewound,
};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

pub use clove_core::{Event, Reporter};

/// A repo's clove-managed golden image and clones, opened from a normal
/// (non-bare) local checkout -- the same checkout a CI runner or an agent
/// session would otherwise `git clone` into fresh every time.
pub struct Repo {
    clove: clove_core::Clove,
}

/// Collects every [`Event`] a long operation reports, with its own
/// wall-clock timestamp relative to when the collector was made -- enough
/// to turn into the before/after numbers `docs/clove-workspaces-bench.md`
/// reports, without the caller needing its own `Reporter`.
#[derive(Default)]
pub struct Timeline {
    started: Mutex<Option<Instant>>,
    events: Mutex<Vec<TimedEvent>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TimedEvent {
    pub at_ms: f64,
    pub event: Event,
}

impl Timeline {
    pub fn new() -> Self {
        Self {
            started: Mutex::new(Some(Instant::now())),
            events: Mutex::new(Vec::new()),
        }
    }

    pub fn events(&self) -> Vec<TimedEvent> {
        self.events.lock().expect("timeline lock").clone()
    }

    pub fn elapsed_ms(&self) -> f64 {
        self.started
            .lock()
            .expect("timeline lock")
            .map(|s| s.elapsed().as_secs_f64() * 1000.0)
            .unwrap_or(0.0)
    }
}

impl Reporter for Timeline {
    fn event(&self, event: Event) {
        let at_ms = self.elapsed_ms();
        self.events
            .lock()
            .expect("timeline lock")
            .push(TimedEvent { at_ms, event });
    }
}

/// What `ready` returns: the clone clove-core made, plus how long it took
/// end to end (wall clock, including the lock wait and the only-changed
/// setup steps -- not just the sum of its own timed sub-steps).
#[derive(Debug, Clone, Serialize)]
pub struct ReadyWorkspace {
    pub info: CloneInfo,
    pub wall_ms: f64,
}

impl Repo {
    /// Opens the repo rooted at `checkout` (a normal git checkout clove can
    /// manage -- not the golden image itself, not a bare mirror).
    pub fn open(checkout: &Path) -> Result<Self> {
        let clove = clove_core::Clove::open(checkout)
            .with_context(|| format!("open {} as a clove-managed repo", checkout.display()))?;
        Ok(Self { clove })
    }

    /// Like [`open`], except clove's own state dir and clone root are
    /// redirected onto `state`/`clone_root` instead of `Clove::open`'s real
    /// defaults (a `~/.clove`-equivalent location derived from
    /// `clove_core::repo::state_home`), and `base` replaces whatever the
    /// checkout's own git config would pick. The same override clove-core's
    /// own tests apply directly to a raw `Clove` (see its crate's
    /// `UPSTREAM.md`, "test-util feature"), exposed here as a constructor
    /// because `clove` is a private field: a dependent crate's tests (this
    /// one has one -- `rit-workspaces-node`) cannot reach into it the way
    /// this crate's own `#[cfg(test)] mod tests` can. Disk-image-free when
    /// the caller has also called [`clove_core::backend::dir::use_on_this_thread`]
    /// on the current thread first.
    #[cfg(any(test, feature = "test-util"))]
    pub fn open_for_test(checkout: &Path, state: &Path, clone_root: &Path, base: &str) -> Result<Self> {
        let mut clove = clove_core::Clove::open(checkout)
            .with_context(|| format!("open {} as a clove-managed repo", checkout.display()))?;
        clove.state = state.to_path_buf();
        clove.config.clone_root = clone_root.to_path_buf();
        clove.config.base = base.to_string();
        clove.config.steps = vec![];
        clove.config.env.clear();
        clove.config.fetch = false;
        clove.config.spare = false;
        clove.config.copy = Some(vec![]);
        clove.config.trash.keep_secs = 7 * 86_400;
        Ok(Self { clove })
    }

    pub fn root(&self) -> &Path {
        &self.clove.root
    }

    /// Golden image per repo+default branch, warmed by the repo's detected
    /// steps (clove-core's own `detect`/`steps`): builds it once, idempotent
    /// after that. Call `refresh_on_push` to rebuild after a push to the
    /// default branch instead of calling this again.
    pub fn ensure_golden(&self, r: &dyn Reporter) -> Result<GoldenMeta> {
        if let Some(meta) = self.clove.golden_meta()? {
            return Ok(meta);
        }
        self.clove.init(r)
    }

    /// Freshness refresh on push to the default branch: builds the next
    /// golden generation aside (so `new` during the rebuild still gets the
    /// current one) and swaps it in when done.
    pub fn refresh_on_push(&self, r: &dyn Reporter) -> Result<GoldenMeta> {
        self.clove.refresh(r)
    }

    /// `new(branch) -> ready workspace`: an O(1) copy of the warm golden
    /// image, mounted, registered as a real git worktree on `branch`
    /// (created from the golden's base if it doesn't exist yet), with only
    /// the setup steps whose inputs changed since the golden commit re-run.
    pub fn ready(&self, branch: &str, r: &dyn Reporter) -> Result<ReadyWorkspace> {
        let started = Instant::now();
        let info = self.clove.new_clone(
            &NewOptions {
                branch: Some(branch.to_string()),
                ..Default::default()
            },
            r,
        )?;
        Ok(ReadyWorkspace {
            info,
            wall_ms: started.elapsed().as_secs_f64() * 1000.0,
        })
    }

    /// `new` for a detached CI run at a specific commit/ref instead of a
    /// named branch (a PR head, a tag, a run's own ref).
    pub fn ready_detached(&self, base: &str, r: &dyn Reporter) -> Result<ReadyWorkspace> {
        let started = Instant::now();
        let info = self.clove.new_clone(
            &NewOptions {
                base: Some(base.to_string()),
                detach: true,
                ..Default::default()
            },
            r,
        )?;
        Ok(ReadyWorkspace {
            info,
            wall_ms: started.elapsed().as_secs_f64() * 1000.0,
        })
    }

    pub fn checkpoint(
        &self,
        workspace: &str,
        label: Option<&str>,
        r: &dyn Reporter,
    ) -> Result<CheckpointInfo> {
        self.clove.checkpoint(workspace, label, r)
    }

    pub fn checkpoints(&self, workspace: &str) -> Result<Vec<CheckpointInfo>> {
        self.clove.checkpoints(workspace)
    }

    pub fn rewind(
        &self,
        workspace: &str,
        checkpoint_id: Option<&str>,
        r: &dyn Reporter,
    ) -> Result<Rewound> {
        self.clove.rewind(
            workspace,
            &RewindOptions {
                id: checkpoint_id.map(str::to_string),
                ..Default::default()
            },
            r,
        )
    }

    /// Moves a workspace to the trash (clove's own soft delete: its own
    /// `trash`/`trash_due`/`expire_trash` lifecycle, unchanged).
    pub fn trash(&self, workspace: &str, r: &dyn Reporter) -> Result<()> {
        self.clove.remove(workspace, &RemoveOptions::default(), r)
    }

    pub fn restore(&self, query: &str, as_name: Option<&str>, r: &dyn Reporter) -> Result<Restored> {
        self.clove.restore(query, as_name, r)
    }

    /// `du`: this repo's golden image plus every live clone, each clone's
    /// own (not shared) bytes broken out -- what trashing it would free.
    pub fn disk_usage(&self) -> RepoUsage {
        self.clove.disk_usage()
    }

    pub fn list(&self) -> Result<Vec<CloneInfo>> {
        self.clove.list(false)
    }
}

/// Where a repo's clove-managed checkout lives for a given Rithub
/// `owner/repo`, under one root all of Rithub's workspace hosts share
/// (the CI runner host and any agent-session host). Deterministic so two
/// callers (a workflow step and `rit clone`) agree on the same repo without
/// talking to each other first.
pub fn repo_checkout_path(workspaces_root: &Path, owner: &str, repo: &str) -> PathBuf {
    workspaces_root.join("src").join(owner).join(repo)
}

// -- JSON-encoded forms, for callers across an FFI boundary ----------------
//
// `rit-workspaces-node` (the N-API addon `packages/rithub-cli` loads
// in-process) needs a `String` to hand back across the boundary, not a
// typed struct -- and, being an N-API `cdylib`, it cannot carry any
// `#[cfg(test)] mod tests` of its own: linking a native test *binary* for
// a crate that depends on `napi` fails at link time (the napi/napi-sys
// crates' own module-registration code references host-provided symbols
// like `napi_call_threadsafe_function`, which only exist once dlopen'd
// into a real Node process -- not in a standalone `cargo test` process).
// These three functions live here instead, with zero `napi` dependency,
// so they get real `cargo test` coverage (see `tests.rs`); the addon's own
// `#[napi]`-exported functions are one-line forwards to these plus an
// `anyhow::Error -> napi::Error` conversion, nothing left to test twice.
pub fn ensure_golden_json(repo: &Repo) -> Result<String> {
    let timeline = Timeline::new();
    Ok(serde_json::to_string(&repo.ensure_golden(&timeline)?)?)
}

pub fn ready_json(repo: &Repo, branch: &str) -> Result<String> {
    let timeline = Timeline::new();
    Ok(serde_json::to_string(&repo.ready(branch, &timeline)?)?)
}

pub fn refresh_json(repo: &Repo) -> Result<String> {
    let timeline = Timeline::new();
    Ok(serde_json::to_string(&repo.refresh_on_push(&timeline)?)?)
}

#[cfg(test)]
mod tests;
