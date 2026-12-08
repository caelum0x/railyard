//! N-API bindings onto `rit-workspaces-core`, built as a `cdylib` Node
//! `dlopen`s directly. `packages/rithub-cli/src/workspace.mjs` loads the
//! build this crate produces and calls `ensureGolden`/`ready`/`refresh`
//! as plain in-process function calls -- real arguments in, a real return
//! value or a real thrown `Error` back, nothing printed to stdout and
//! nothing parsed back out of it.
//!
//! This is the fix for the one thing `apps/rit-workspaces/README.md`'s
//! "agent-session call site" previously got wrong: that site used to
//! shell out to `rit-workspace` (`rit-workspaces-cli`'s own binary) and
//! parse its JSON stdout, which is a CLI subprocess from Node's point of
//! view even though `rit-workspace` itself never shells out to anything.
//! `rit-workspaces-cli` still exists (the CI call site, `ci/action.yml`,
//! is a real shell step and genuinely needs a binary -- see the README's
//! "CI call site" section), but `packages/rithub-cli` no longer runs it.
//!
//! No `#[cfg(test)]` in this crate: each exported function below is a
//! one-line forward to `rit-workspaces-core`'s own `..._json` function
//! (`ensure_golden_json`/`ready_json`/`refresh_json`) plus an
//! `anyhow::Error -> napi::Error` conversion. The real logic -- and its
//! real `cargo test` coverage -- lives there, specifically because a
//! crate that depends on `napi` cannot link its own native test *binary*:
//! `napi`/`napi-sys`'s module-registration code references symbols
//! (`napi_call_threadsafe_function` and friends) that only exist once
//! this `cdylib` is `dlopen`'d into a real Node process, not in a
//! standalone `cargo test` process -- a real link failure hit and fixed
//! this same pass, not a hypothetical. See `rit-workspaces-core/src/
//! lib.rs`'s own comment on the `..._json` functions, and that crate's
//! `tests.rs` for the coverage.

use napi_derive::napi;
use rit_workspaces_core::{Repo, ensure_golden_json, ready_json, refresh_json};
use std::path::Path;

fn to_napi_err(e: impl std::fmt::Display) -> napi::Error {
    napi::Error::from_reason(e.to_string())
}

fn open_repo(checkout: &str) -> napi::Result<Repo> {
    Repo::open(Path::new(checkout)).map_err(to_napi_err)
}

/// Builds `checkout`'s golden image if it doesn't have one yet (the
/// repo's detected setup steps run once, the ~70s-shaped cost
/// `docs/clove-workspaces-bench.md` describes); idempotent after that.
/// Returns clove-core's own `GoldenMeta`, JSON-encoded -- `JSON.parse` it
/// on the JS side, the same shape `rit-workspace ensure-golden`'s own
/// `data.golden` field already had.
#[napi]
pub fn ensure_golden(checkout: String) -> napi::Result<String> {
    ensure_golden_json(&open_repo(&checkout)?).map_err(to_napi_err)
}

/// An O(1) copy-on-write clone of `checkout`'s golden image, checked out
/// on `branch` (created from the golden's base if it doesn't exist yet).
/// Returns `rit_workspaces_core::ReadyWorkspace`, JSON-encoded:
/// `{"info": {...CloneInfo, "path": "..."}, "wall_ms": ...}`.
#[napi]
pub fn ready(checkout: String, branch: String) -> napi::Result<String> {
    ready_json(&open_repo(&checkout)?, &branch).map_err(to_napi_err)
}

/// Freshness refresh on a push to `checkout`'s default branch: builds the
/// next golden generation aside and swaps it in when done, so a `ready`
/// mid-refresh still gets the current generation. Returns the new
/// `GoldenMeta`, JSON-encoded, same shape as `ensure_golden`'s.
#[napi]
pub fn refresh(checkout: String) -> napi::Result<String> {
    refresh_json(&open_repo(&checkout)?).map_err(to_napi_err)
}
