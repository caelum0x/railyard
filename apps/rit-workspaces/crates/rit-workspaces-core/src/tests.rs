//! `Repo`'s own lifecycle, end to end through clove-core's plain-folder
//! test store (`clove_core::backend::dir`, reached only because
//! `clove-core`'s `test-util` feature is on for this crate's
//! `[dev-dependencies]` -- see its own `UPSTREAM.md`). Real git, no disk
//! images, no root: the same pattern upstream's own `lifecycle_tests.rs`
//! uses for `Clove` itself, one layer down from what this crate wraps.
//!
//! What this proves that a mock wouldn't: `Repo::ensure_golden`/`ready`/
//! `refresh_on_push` really do forward to `clove-core`'s own `Clove::init`/
//! `new_clone`/`refresh` with the right arguments and really do return the
//! shapes `rit-workspaces-cli` and `rit-workspaces-node` both serialize to
//! JSON for their two real callers (a CI workflow step and
//! `packages/rithub-cli`).

use crate::{Repo, Timeline, ensure_golden_json, ready_json, refresh_json, repo_checkout_path};
use clove_core::Silent;
use std::path::{Path, PathBuf};
use std::process::Command;

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn commit(root: &Path, file: &str, body: &str) {
    std::fs::write(root.join(file), body).unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", file]);
}

/// A repo with one commit on `main`, opened through `Repo` (not raw
/// `Clove`) on clove-core's no-disk-image test store, and no golden image
/// yet -- each test calls `ensure_golden`/`ready` itself so the assertion
/// is on `Repo`'s own wrapper behavior, not on setup this helper already
/// did for it.
fn repo() -> (tempfile::TempDir, Repo) {
    clove_core::backend::dir::use_on_this_thread();
    let t = tempfile::tempdir().unwrap();
    // As git records them: macOS temp dirs sit behind a symlink.
    let tmp = t.path().canonicalize().unwrap();
    let root = tmp.join("app");
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    commit(&root, "README.md", "one\n");

    let state = tmp.join("state");
    let clone_root = tmp.join("app.clove");
    let repo = Repo::open_for_test(&root, &state, &clone_root, "main").unwrap();
    (t, repo)
}

#[test]
fn ensure_golden_is_idempotent_and_warms_once() {
    let (_t, repo) = repo();
    let first = repo.ensure_golden(&Silent).unwrap();
    assert_eq!(first.generation, 1);
    // Second call must not rebuild: same generation, not `generation + 1`.
    let second = repo.ensure_golden(&Silent).unwrap();
    assert_eq!(second.generation, 1);
    assert_eq!(second.commit, first.commit);
}

#[test]
fn ready_returns_a_worktree_on_the_requested_branch() {
    let (_t, repo) = repo();
    let timeline = Timeline::new();
    repo.ensure_golden(&timeline).unwrap();

    let ws = repo.ready("feat/instant", &timeline).unwrap();
    assert_eq!(ws.info.branch.as_deref(), Some("feat/instant"));
    assert!(ws.info.mounted);
    assert_eq!(std::fs::read_to_string(ws.info.path.join("README.md")).unwrap(), "one\n");
    // `ready`'s own wall-clock cost is recorded on the `ReadyWorkspace` it
    // returns, as its own `Instant` (not the shared `Timeline`) measured it.
    assert!(ws.wall_ms >= 0.0);
    // `Timeline` (this crate's own `Reporter`, not `clove_core::Silent`)
    // really collected what `init` reported during `ensure_golden` above.
    assert!(!timeline.events().is_empty(), "ensure_golden should report at least one Event");
}

#[test]
fn ready_detached_checks_out_a_specific_ref_not_a_branch() {
    let (_t, repo) = repo();
    let golden = repo.ensure_golden(&Silent).unwrap();
    let ws = repo.ready_detached(&golden.commit, &Silent).unwrap();
    assert!(ws.info.mounted);
    // Detached: `new_clone` was asked for `base`, not `branch`, so there is
    // no branch name recorded for this clone.
    assert!(ws.info.branch.is_none());
}

#[test]
fn refresh_on_push_bumps_the_golden_generation() {
    let (t, repo) = repo();
    let first = repo.ensure_golden(&Silent).unwrap();
    assert_eq!(first.generation, 1);

    // A push to the default branch: a new commit lands before the refresh.
    commit(&t.path().canonicalize().unwrap().join("app"), "second.txt", "two\n");
    let refreshed = repo.refresh_on_push(&Silent).unwrap();
    assert_eq!(refreshed.generation, 2);
    assert_ne!(refreshed.commit, first.commit);

    // A `ready` after the refresh sees the new commit's content, proving
    // the swap-in (not just the metadata bump) really happened. A fresh
    // branch, not `main`: `main` is already checked out in the main
    // checkout itself (`repo()`'s own `root`), and git refuses to check
    // the same branch out into a second worktree.
    let ws = repo.ready("feat/after-refresh", &Silent).unwrap();
    assert_eq!(std::fs::read_to_string(ws.info.path.join("second.txt")).unwrap(), "two\n");
}

#[test]
fn checkpoint_and_rewind_round_trip_through_repo() {
    let (_t, repo) = repo();
    repo.ensure_golden(&Silent).unwrap();
    let ws = repo.ready("feat/checkpointed", &Silent).unwrap();

    std::fs::write(ws.info.path.join("scratch.txt"), "work in progress\n").unwrap();
    // `label` becomes the checkpoint's own `id` (clove-core's own
    // `Clove::checkpoint`: a given label is sanitized and used as the id
    // directly, not stored as a separate field) -- see `CheckpointMeta`.
    // `before-rewind` itself is reserved (clove-core's own `BEFORE_REWIND`
    // constant: the name it uses for the state a rewind replaces), so a
    // caller-chosen label can't collide with it.
    let cp = repo.checkpoint(&ws.info.name, Some("before-overwrite"), &Silent).unwrap();
    assert_eq!(cp.meta.id, "before-overwrite");
    assert_eq!(repo.checkpoints(&ws.info.name).unwrap().len(), 1);

    std::fs::write(ws.info.path.join("scratch.txt"), "overwritten\n").unwrap();
    repo.rewind(&ws.info.name, Some(&cp.meta.id), &Silent).unwrap();
    assert_eq!(std::fs::read_to_string(ws.info.path.join("scratch.txt")).unwrap(), "work in progress\n");
}

/// Pure function, no I/O: both real callers (a CI workflow step and `rit
/// clone`) compute this path independently and must land on the same
/// value with no coordination.
#[test]
fn repo_checkout_path_is_deterministic_across_callers() {
    let root = PathBuf::from("/var/lib/rit-workspaces");
    let a = repo_checkout_path(&root, "caelum0x", "homeplan");
    let b = repo_checkout_path(&root, "caelum0x", "homeplan");
    assert_eq!(a, b);
    assert_eq!(a, root.join("src").join("caelum0x").join("homeplan"));
}

// -- `..._json`: what `rit-workspaces-node`'s N-API wrappers forward to --
//
// These live here, not in `rit-workspaces-node`, because that crate
// cannot link a native `cargo test` binary at all once it depends on
// `napi` (see this crate's own `lib.rs`, right above where `..._json` is
// defined, for the link error that proved it). Testing them here, with
// no `napi` dependency in this crate at all, is the real coverage for
// that logic -- `rit-workspaces-node`'s own three functions are one-line
// forwards to these plus an `anyhow::Error -> napi::Error` conversion,
// nothing left over to test a second time.

#[test]
fn ensure_golden_json_round_trips_through_json_parse() {
    let (_t, repo) = repo();
    let out = ensure_golden_json(&repo).unwrap();
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["generation"], 1);
    assert!(v["commit"].is_string());
}

#[test]
fn ready_json_round_trips_and_the_path_it_reports_is_real() {
    let (_t, repo) = repo();
    ensure_golden_json(&repo).unwrap();
    let out = ready_json(&repo, "feat/node-addon").unwrap();
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["info"]["branch"], "feat/node-addon");
    let path = v["info"]["path"].as_str().unwrap();
    assert!(path.contains("feat-node-addon"), "{path}");
    assert!(v["wall_ms"].as_f64().unwrap() >= 0.0);
    assert_eq!(std::fs::read_to_string(Path::new(path).join("README.md")).unwrap(), "one\n");
}

#[test]
fn refresh_json_round_trips_and_bumps_the_generation() {
    let (t, repo) = repo();
    ensure_golden_json(&repo).unwrap();
    commit(&t.path().canonicalize().unwrap().join("app"), "second.txt", "two\n");
    let out = refresh_json(&repo).unwrap();
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["generation"], 2);
}

#[test]
fn ready_json_before_ensure_golden_is_a_real_error_not_a_panic() {
    let (_t, repo) = repo();
    let err = ready_json(&repo, "feat/no-golden-yet").expect_err("ready before ensure_golden must fail");
    assert!(!err.to_string().is_empty());
}
