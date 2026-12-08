//! Which clones are done: their pull request is merged and nothing on them is
//! missing from the base. Squash merges leave no ancestry, so the proof is the
//! PR's head commit from GitHub (via `gh`), not `git branch --merged`.

use crate::git;
use crate::history::By;
use crate::repo::{CloneInfo, Clove, read_json, write_json};
use crate::util::now_unix;
use crate::worktrees::OtherWorktree;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PrState {
    Open,
    Merged,
    Closed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pr {
    pub number: u32,
    pub state: PrState,
    pub head_oid: String,
    pub title: String,
    pub url: String,
    /// Open PRs only: failing checks, review asking for changes, conflicts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attention: Option<crate::attention::Attention>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// Merged, nothing left that the base lacks, no local changes.
    Prune,
    /// Merged, but something would be lost: commits after the merge, or edits.
    Review,
    Keep,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MergeCheck {
    pub clone: String,
    pub branch: Option<String>,
    pub head: Option<String>,
    pub pr: Option<Pr>,
    pub verdict: Verdict,
    pub reason: String,
    /// What removing it frees.
    pub own_bytes: u64,
}

/// A plain git worktree (not a clone) judged the same way: `Prune` means
/// `git worktree remove` loses nothing.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorktreeCheck {
    pub name: String,
    pub path: PathBuf,
    pub branch: Option<String>,
    pub head: Option<String>,
    pub pr: Option<Pr>,
    pub verdict: Verdict,
    pub reason: String,
}

/// How often the service's PR watcher asks GitHub.
pub const PR_TICK_SECS: u64 = 60;
/// Without a live watcher, how long an open app or TUI trusts the last check.
pub const PR_UI_SECS: u64 = 300;

/// The PR watcher's own state, next to the prune cache.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PrWatch {
    pub ticked_at: u64,
    /// `prune.auto` at that tick: merged clones go on their own.
    #[serde(default)]
    pub auto_prune: bool,
}

impl PrWatch {
    /// Ticked recently enough that a UI can rely on it instead of asking GitHub.
    pub fn live(&self) -> bool {
        now_unix().saturating_sub(self.ticked_at) < 3 * PR_TICK_SECS
    }
}

/// Last check, so `clove ls` can show PRs without asking GitHub.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PruneCache {
    pub checked_at: u64,
    pub checks: Vec<MergeCheck>,
    #[serde(default)]
    pub worktrees: Vec<WorktreeCheck>,
}

/// Clones and plain worktrees from one PR check.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Checks {
    pub clones: Vec<MergeCheck>,
    pub worktrees: Vec<WorktreeCheck>,
    /// GitHub could not be asked; only local proofs counted.
    pub warning: Option<String>,
}

/// What cleanup found and, when applied, did: leftovers from interrupted
/// runs, merged clones and merged plain worktrees.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Cleanup {
    /// When GitHub was asked (unix seconds); None when this is the last check
    /// replayed from the cache, without a fresh one.
    pub checked_at: Option<u64>,
    pub leftovers: Vec<String>,
    pub checks: Vec<MergeCheck>,
    pub worktrees: Vec<WorktreeCheck>,
    /// GitHub could not be asked; only local proofs counted.
    pub warning: Option<String>,
    pub removed: Vec<String>,
    pub removed_worktrees: Vec<PathBuf>,
    /// Merged ones that could not be removed, with why.
    pub kept: Vec<String>,
}

/// How far a PR check is, for a UI to show while it waits.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(tag = "stage", rename_all = "snake_case")]
pub enum CheckProgress {
    /// One request to GitHub for this many branches is on its way.
    GitHub { branches: usize },
    /// GitHub answered; `total` merged clones and worktrees get a look for
    /// uncommitted changes and commits after their PR.
    Local { done: usize, total: usize },
}

impl CheckProgress {
    /// One line for a terminal: "asking GitHub about 13 branches".
    pub fn describe(&self) -> String {
        let s = |n: usize| if n == 1 { "" } else { "s" };
        match *self {
            Self::GitHub { branches } => format!(
                "asking GitHub about {branches} branch{}",
                if branches == 1 { "" } else { "es" }
            ),
            Self::Local { done, total } => format!(
                "checking {total} merged clone{} for changes, {done} of {total}",
                s(total)
            ),
        }
    }
}

/// A progress callback that ignores everything.
pub fn no_progress(_: CheckProgress) {}

impl Clove {
    /// Finds leftovers and merged clones and worktrees. `apply` removes the
    /// leftovers and every `Prune` one, with its branch; a failure becomes a
    /// warning and a `kept` line. Shared by the TUI and the app.
    pub fn cleanup(&self, apply: bool, r: &dyn crate::events::Reporter) -> Result<Cleanup> {
        self.cleanup_with(apply, r, &no_progress)
    }

    /// [`Clove::cleanup`], telling `progress` how the PR check goes. A
    /// listing scans for leftovers while GitHub answers.
    pub fn cleanup_with(
        &self,
        apply: bool,
        r: &dyn crate::events::Reporter,
        progress: &(dyn Fn(CheckProgress) + Sync),
    ) -> Result<Cleanup> {
        let (leftovers, checks) = if apply {
            (self.gc(true)?, self.all_merge_checks_with(true, progress)?)
        } else {
            std::thread::scope(|s| {
                let gc = s.spawn(|| self.gc(false));
                let checks = self.all_merge_checks_with(true, progress);
                let gc = gc.join().map_err(|_| anyhow::anyhow!("leftover scan panicked"))?;
                anyhow::Ok((gc?, checks?))
            })?
        };
        let mut out = Cleanup {
            checked_at: Some(now_unix()),
            leftovers,
            checks: checks.clones,
            worktrees: checks.worktrees,
            warning: checks.warning,
            ..Default::default()
        };
        if !apply {
            return Ok(out);
        }
        for m in out.checks.iter().filter(|m| m.verdict == Verdict::Prune) {
            let opts = prune_options(By::Prune, &m.reason);
            match self.remove(&m.clone, &opts, r) {
                Ok(()) => out.removed.push(m.clone.clone()),
                Err(e) => {
                    let msg = format!("kept {}: {e:#}", m.clone);
                    r.event(crate::events::Event::Warn { message: msg.clone() });
                    out.kept.push(msg);
                }
            }
        }
        let (removed, kept) = self.remove_merged_worktrees(&out.worktrees, r);
        out.removed_worktrees = removed;
        out.kept.extend(kept);
        Ok(out)
    }

    /// With `prune.auto` on: removes the clones a fresh check proves merged
    /// and clean, unless something has them open or git saw activity in them
    /// within [`AUTO_IDLE_SECS`]. Never mounts a clone to look inside, never
    /// touches plain worktrees, and does nothing when GitHub can't be asked.
    /// Each removal lands in the history.
    pub fn auto_prune(&self, r: &dyn crate::events::Reporter) -> Result<Vec<String>> {
        if !self.config.prune.auto {
            return Ok(vec![]);
        }
        let (checks, warning) = self.merge_checks(false)?;
        if warning.is_some() {
            return Ok(vec![]);
        }
        Ok(self.auto_prune_checks(&checks, r))
    }

    /// The removal half of [`Clove::auto_prune`], on checks already made.
    pub fn auto_prune_checks(&self, checks: &[MergeCheck], r: &dyn crate::events::Reporter) -> Vec<String> {
        let now = crate::util::now_unix();
        let mut removed = vec![];
        for m in checks.iter().filter(|m| m.verdict == Verdict::Prune) {
            if !matches!(self.clone_meta(&m.clone), Ok(Some(_))) {
                continue;
            }
            if now.saturating_sub(self.last_activity(&m.clone)) < AUTO_IDLE_SECS {
                continue;
            }
            // Something holding it (often a TUI's or the app's watcher, which
            // lets go once it is marked) defers it to the remove-pending waiter.
            let opts = prune_options(By::AutoPrune, &m.reason);
            match self.remove_or_defer(&m.clone, &opts, r) {
                Ok(crate::ops::Removal::Removed) => removed.push(m.clone.clone()),
                Ok(crate::ops::Removal::WhenFree(_)) => {}
                Err(e) => r.event(crate::events::Event::Warn {
                    message: format!("auto-prune kept {}: {e:#}", m.clone),
                }),
            }
        }
        removed
    }

    /// Newest of: clone creation, and git's own files for it (index, HEAD,
    /// reflog), which change on every commit, checkout or staged edit.
    fn last_activity(&self, name: &str) -> u64 {
        let admin = self.clone_admin(name);
        let mtime = |p: std::path::PathBuf| {
            std::fs::metadata(p)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs())
        };
        [
            mtime(self.clone_dir(name)),
            mtime(admin.join("index")),
            mtime(admin.join("HEAD")),
            mtime(admin.join("logs").join("HEAD")),
        ]
        .into_iter()
        .max()
        .unwrap_or(0)
    }

    fn prune_cache_path(&self) -> std::path::PathBuf {
        self.state.join("prune.json")
    }

    pub fn prune_cache(&self) -> Option<PruneCache> {
        read_json(&self.prune_cache_path()).ok().flatten()
    }

    /// The last check as a cleanup listing, for a UI to show at once while a
    /// fresh one runs: no leftovers, and only clones that still exist.
    pub fn cleanup_cached(&self) -> Option<Cleanup> {
        let c = self.prune_cache()?;
        let names = self.clone_names().unwrap_or_default();
        Some(Cleanup {
            checked_at: Some(c.checked_at),
            checks: c
                .checks
                .into_iter()
                .filter(|m| names.contains(&m.clone))
                .collect(),
            worktrees: c.worktrees.into_iter().filter(|w| w.path.exists()).collect(),
            ..Default::default()
        })
    }

    fn pr_watch_path(&self) -> std::path::PathBuf {
        self.state.join("pr-watch.json")
    }

    /// What the service's PR watcher last saw, if it runs for this repo.
    pub fn pr_watch(&self) -> Option<PrWatch> {
        read_json(&self.pr_watch_path()).ok().flatten()
    }

    /// PR checks for an open app or TUI: the cache while the service's
    /// watcher is live or the last check is under [`PR_UI_SECS`] old (another
    /// UI may have made it), a fresh GitHub check otherwise or with `force`.
    pub fn pr_checks_for_ui(&self, force: bool) -> Result<Vec<MergeCheck>> {
        if force {
            return Ok(self.merge_checks(false)?.0);
        }
        // Upstream also asks `crate::service::watches_prs()` -- whether its
        // own background daemon is currently live -- before trusting a
        // slightly-stale cache. This product never runs that daemon
        // (`service/` was cut; see clove-core/UPSTREAM.md), so a cached
        // check here is only ever trusted while still `recent`, below.
        let watched = false;
        let recent = |c: &PruneCache| now_unix().saturating_sub(c.checked_at) < PR_UI_SECS;
        if let Some(c) = self.prune_cache().filter(|c| watched || recent(c)) {
            return Ok(c.checks);
        }
        Ok(self.merge_checks(false)?.0)
    }

    /// One tick of the service's PR watcher: one GitHub query for every
    /// clone and worktree branch (none when there are none), so opened,
    /// merged and closed PRs show up within [`PR_TICK_SECS`]. With
    /// `prune.auto` on, removes what the check proves merged.
    pub fn watch_prs(&self, r: &dyn crate::events::Reporter) -> Result<Vec<String>> {
        let _ = write_json(
            &self.pr_watch_path(),
            &PrWatch {
                ticked_at: now_unix(),
                auto_prune: self.config.prune.auto,
            },
        );
        self.expire_trash();
        if self.config.prune.auto {
            return self.auto_prune(r);
        }
        self.merge_checks(false)?;
        Ok(vec![])
    }

    /// Classifies every clone. With `mount`, unmounted clones are mounted for a
    /// moment to check for local edits; without, they land in review.
    /// Returns the checks and a warning when GitHub could not be asked (then
    /// only local proofs count, and nothing is called merged without one).
    pub fn merge_checks(&self, mount: bool) -> Result<(Vec<MergeCheck>, Option<String>)> {
        let c = self.all_merge_checks(mount)?;
        Ok((c.clones, c.warning))
    }

    /// [`Clove::merge_checks`] plus the repo's plain git worktrees, in the
    /// same GitHub request. Both land in the prune cache.
    pub fn all_merge_checks(&self, mount: bool) -> Result<Checks> {
        self.all_merge_checks_with(mount, &no_progress)
    }

    /// [`Clove::all_merge_checks`], telling `progress` how it goes.
    pub fn all_merge_checks_with(
        &self,
        mount: bool,
        progress: &(dyn Fn(CheckProgress) + Sync),
    ) -> Result<Checks> {
        let checks = self.checks_core(mount, progress, |asks| self.ask_github(asks))?;
        self.save_checks(&checks);
        Ok(checks)
    }

    /// PRs for (key, branch) pairs from GitHub, or a warning saying why not.
    fn ask_github(&self, asks: &[(String, String)]) -> (BTreeMap<String, Pr>, Option<String>) {
        let Some((owner, repo)) = github_remote(&self.root, &self.config.base) else {
            return (
                BTreeMap::new(),
                Some("no GitHub remote: squash-merged PRs can't be detected".into()),
            );
        };
        if !which("gh") {
            return (
                BTreeMap::new(),
                Some("`gh` (GitHub's CLI) is not installed: squash-merged PRs can't be detected".into()),
            );
        }
        match lookup_prs(&self.root, &owner, &repo, asks) {
            Ok(p) => (p, None),
            Err(e) => (
                BTreeMap::new(),
                Some(format!("GitHub lookup failed, so only local proofs count: {e:#}")),
            ),
        }
    }

    /// [`Clove::all_merge_checks`] with the PR lookup given: (clone name or
    /// worktree key, branch) pairs in, PRs by key and a warning out.
    pub fn merge_checks_with(
        &self,
        mount: bool,
        lookup: impl FnOnce(&[(String, String)]) -> (BTreeMap<String, Pr>, Option<String>),
    ) -> Result<Checks> {
        let checks = self.checks_core(mount, &no_progress, lookup)?;
        self.save_checks(&checks);
        Ok(checks)
    }

    fn save_checks(&self, c: &Checks) {
        let _ = write_json(
            &self.prune_cache_path(),
            &PruneCache {
                checked_at: now_unix(),
                checks: c.clones.clone(),
                worktrees: c.worktrees.clone(),
            },
        );
    }

    /// The check itself, without saving it. Branches come from git's files
    /// (no status, no sizes), GitHub is asked once, and only what a PR (or a
    /// detached head) could let go gets a closer look: mounted if `mount`
    /// asks, checked for changes, measured. Those run a few at a time.
    pub(crate) fn checks_core(
        &self,
        mount: bool,
        progress: &(dyn Fn(CheckProgress) + Sync),
        lookup: impl FnOnce(&[(String, String)]) -> (BTreeMap<String, Pr>, Option<String>),
    ) -> Result<Checks> {
        let infos = self
            .clone_names()?
            .iter()
            .map(|n| self.info_bare(n))
            .collect::<Result<Vec<_>>>()?;
        let others = self.other_worktrees(false).unwrap_or_default();
        let base_short = self
            .config
            .base
            .split_once('/')
            .map_or(self.config.base.as_str(), |(_, b)| b);
        let mut asks: Vec<(String, String)> = infos
            .iter()
            .filter_map(|i| Some((i.name.clone(), i.branch.clone()?)))
            .collect();
        // A worktree on the base branch has no PR of its own.
        asks.extend(others.iter().filter_map(|w| {
            let b = w.branch.clone().filter(|b| b != base_short)?;
            Some((wt_key(&w.path), b))
        }));
        if !asks.is_empty() {
            progress(CheckProgress::GitHub { branches: asks.len() });
        }
        let (prs, warning) = lookup(&asks);
        // Uncommitted changes only matter where a PR (or a detached head
        // already in the base) would let it go: ask git there only.
        let candidate = |key: &str, branch: &Option<String>| match prs.get(key) {
            Some(p) => p.state == PrState::Merged,
            None => branch.is_none(),
        };
        let total = infos.iter().filter(|i| candidate(&i.name, &i.branch)).count()
            + others
                .iter()
                .filter(|w| candidate(&wt_key(&w.path), &w.branch))
                .count();
        progress(CheckProgress::Local { done: 0, total });
        let done = std::sync::atomic::AtomicUsize::new(0);
        let tick = || {
            let done = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            progress(CheckProgress::Local { done, total });
        };
        let checks = crate::util::par_map(&infos, LOCAL_CHECKS, |i| {
            let pr = prs.get(&i.name).cloned();
            if !candidate(&i.name, &i.branch) {
                return self.classify(i, pr);
            }
            let i = self.closer_look(i, mount);
            let m = self.classify(&i, pr);
            tick();
            m
        });
        let worktrees = crate::util::par_map(&others, LOCAL_CHECKS, |w| {
            let key = wt_key(&w.path);
            let pr = prs.get(&key).cloned();
            if !candidate(&key, &w.branch) {
                return self.classify_worktree(w, pr);
            }
            let mut w = w.clone();
            self.fill_status(&mut w);
            let m = self.classify_worktree(&w, pr);
            tick();
            m
        });
        Ok(Checks {
            clones: checks,
            worktrees,
            warning,
        })
    }

    /// A clone a PR may let go: its status and size. With `mount`, an
    /// unmounted one is mounted for a moment; without, it stays unknown.
    fn closer_look(&self, i: &CloneInfo, mount: bool) -> CloneInfo {
        if i.mounted {
            return self.info_live(&i.name).unwrap_or_else(|_| i.clone());
        }
        if !mount {
            return self.info(&i.name, false).unwrap_or_else(|_| i.clone());
        }
        let _ = self.mount(&i.name);
        let out = self.info_live(&i.name).unwrap_or_else(|_| i.clone());
        let _ = self.unmount(&i.name, false);
        out
    }

    /// Plain worktrees only go on a merged PR's proof: no PR (a detached
    /// checkout, another tool's worktree) always stays.
    pub(crate) fn classify_worktree(&self, w: &OtherWorktree, pr: Option<Pr>) -> WorktreeCheck {
        let mk = |verdict, reason: String, pr: Option<Pr>| WorktreeCheck {
            name: w.name.clone(),
            path: w.path.clone(),
            branch: w.branch.clone(),
            head: w.head.clone(),
            pr,
            verdict,
            reason,
        };
        if w.missing {
            return mk(Verdict::Keep, "folder is gone".into(), pr);
        }
        let (Some(_), Some(head)) = (&w.branch, w.head.clone()) else {
            return mk(Verdict::Keep, "detached, no PR".into(), pr);
        };
        let proven = match &pr {
            Some(p) if p.state == PrState::Merged => {
                match merged_proof(&self.root, &self.config.base, &head, p) {
                    Ok(r) => r,
                    Err(r) => return mk(Verdict::Review, r, pr),
                }
            }
            Some(p) => return mk(Verdict::Keep, pr_word(p), pr),
            None => return mk(Verdict::Keep, "no PR".into(), pr),
        };
        if w.locked {
            let why = w
                .lock_reason
                .as_deref()
                .map(|r| format!(" ({r})"))
                .unwrap_or_default();
            return mk(Verdict::Review, format!("{proven}, but locked{why}"), pr);
        }
        match w.dirty {
            Some(true) => mk(
                Verdict::Review,
                format!("{proven}, but has uncommitted changes"),
                pr,
            ),
            None => mk(
                Verdict::Review,
                format!("{proven}, but couldn't check for changes"),
                pr,
            ),
            Some(false) => mk(Verdict::Prune, proven, pr),
        }
    }

    fn classify(&self, i: &CloneInfo, pr: Option<Pr>) -> MergeCheck {
        let base = &self.config.base;
        let root = &self.root;
        let mk = |verdict, reason: String, pr: Option<Pr>| MergeCheck {
            clone: i.name.clone(),
            branch: i.branch.clone(),
            head: i.head.clone(),
            pr,
            verdict,
            reason,
            own_bytes: i.own_bytes,
        };
        // Mid-rebase or merge, HEAD is a temporary commit: nothing to judge.
        if let Some(op) = i.operation {
            return mk(Verdict::Keep, format!("{} stopped on conflicts", op.word()), pr);
        }
        let Some(head) = i.head.clone() else {
            return mk(Verdict::Keep, "no commit".into(), pr);
        };
        let in_base = git::ok(root, &["merge-base", "--is-ancestor", &head, base]);
        let proven = match &pr {
            Some(p) if p.state == PrState::Merged => match merged_proof(root, base, &head, p) {
                Ok(r) => Some(r),
                Err(r) => return mk(Verdict::Review, r, pr),
            },
            Some(p) => return mk(Verdict::Keep, pr_word(p), pr),
            // No PR: a branch may be fresh work or a pulled base, which look the
            // same, so it stays. A detached checkout of base history holds nothing.
            None if in_base && i.branch.is_none() => Some(format!("detached, already in {base}")),
            None => return mk(Verdict::Keep, "no PR".into(), pr),
        };
        let reason = proven.unwrap_or_default();
        match i.dirty {
            Some(true) => mk(
                Verdict::Review,
                format!("{reason}, but has uncommitted changes"),
                pr,
            ),
            None => mk(
                Verdict::Review,
                format!("{reason}, but couldn't mount it to check for changes"),
                pr,
            ),
            Some(false) => mk(Verdict::Prune, reason, pr),
        }
    }
}

/// Clones looked at side by side once GitHub has answered: enough to hide
/// git's latency, few enough not to fight over the disk.
const LOCAL_CHECKS: usize = 4;

/// Auto-prune leaves a clone alone until git has been quiet in it this long.
pub const AUTO_IDLE_SECS: u64 = 3600;

/// Options for removing what a check proved merged.
pub fn prune_options(by: By, reason: &str) -> crate::ops::RemoveOptions {
    crate::ops::RemoveOptions {
        force: false,
        delete_branch: true,
        branch_merged: true,
        unlock: false,
        by,
        reason: Some(reason.to_string()),
        teardown: Default::default(),
        purge: false,
    }
}

/// Key for a plain worktree among the clone names in a PR lookup.
fn wt_key(path: &Path) -> String {
    format!("worktree:{}", path.display())
}

fn pr_word(p: &Pr) -> String {
    let s = if p.state == PrState::Open {
        "open"
    } else {
        "closed, not merged"
    };
    format!("PR #{} {s}", p.number)
}

/// Whether merged PR `p` covers `head`: Ok with the proof, or Err saying
/// what came after it.
fn merged_proof(root: &Path, base: &str, head: &str, p: &Pr) -> Result<String, String> {
    ensure_object(root, &p.head_oid, p.number);
    let in_base = git::ok(root, &["merge-base", "--is-ancestor", head, base]);
    if p.head_oid.starts_with(head) || head.starts_with(&p.head_oid) {
        Ok(format!("PR #{} merged", p.number))
    } else if git::ok(root, &["merge-base", "--is-ancestor", head, &p.head_oid]) {
        Ok(format!("PR #{} merged (contains this tip)", p.number))
    } else if in_base || merge_is_noop(root, base, head) {
        Ok(format!("PR #{} merged, nothing left that {base} lacks", p.number))
    } else {
        let extra = git::count_commits(root, &format!("{}..{head}", p.head_oid)).unwrap_or(0);
        Err(format!(
            "PR #{} merged, but {extra} commit{} after it",
            p.number,
            if extra == 1 { "" } else { "s" }
        ))
    }
}

/// A merge of `head` into `base` would change nothing.
fn merge_is_noop(root: &Path, base: &str, head: &str) -> bool {
    let tree = git::out(root, &["merge-tree", "--write-tree", base, head]);
    let base_tree = git::out(root, &["rev-parse", &format!("{base}^{{tree}}")]);
    matches!((tree, base_tree), (Ok(t), Ok(b)) if t.lines().next() == Some(b.trim()))
}

/// The PR head may never have been fetched (someone else pushed it, or the
/// branch was deleted). GitHub keeps it as refs/pull/N/head.
fn ensure_object(root: &Path, oid: &str, number: u32) {
    if git::ok(root, &["cat-file", "-e", &format!("{oid}^{{commit}}")]) {
        return;
    }
    let _ = git::run_ok(
        root,
        &["fetch", "--quiet", "origin", &format!("refs/pull/{number}/head")],
    );
}

/// (owner, repo) of the base's remote when it is on GitHub and `gh` exists.
pub(crate) fn github_repo(root: &Path, base: &str) -> Option<(String, String)> {
    github_remote(root, base).filter(|_| which("gh"))
}

/// (owner, repo) of the base's remote when it is on GitHub.
fn github_remote(root: &Path, base: &str) -> Option<(String, String)> {
    let remote = git::split_remote_ref(root, base)
        .map(|(r, _)| r)
        .unwrap_or_else(|| "origin".into());
    let url = git::out(root, &["remote", "get-url", &remote]).ok()?;
    let path = url
        .trim()
        .strip_prefix("git@github.com:")
        .or_else(|| url.trim().strip_prefix("https://github.com/"))
        .or_else(|| url.trim().strip_prefix("ssh://git@github.com/"))?;
    let (owner, repo) = path
        .trim_end_matches('/')
        .trim_end_matches(".git")
        .split_once('/')?;
    Some((owner.to_string(), repo.to_string()))
}

fn which(bin: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(bin).is_file()))
}

/// How long one GraphQL request may take before clove gives up on it.
const GH_TIMEOUT: Duration = Duration::from_secs(20);

/// The GraphQL query for every (id, branch), and which alias answers for
/// which id: PRs whose head is the branch (newest first), or the PR itself
/// for `pr/N` branches, with what PR attention needs.
pub(crate) fn prs_query(
    owner: &str,
    repo: &str,
    asks: &[(String, String)],
) -> Result<(String, BTreeMap<String, String>)> {
    let fields = format!(
        "number state headRefOid title url isCrossRepository {}",
        crate::attention::GRAPHQL_FIELDS
    );
    let mut parts = vec![];
    let mut keys = BTreeMap::new();
    for (n, (id, b)) in asks.iter().enumerate() {
        let key = format!("c{n}");
        let pr_number = b.strip_prefix("pr/").and_then(|s| s.parse::<u32>().ok());
        parts.push(match pr_number {
            Some(num) => format!("{key}: pullRequest(number: {num}) {{ {fields} }}"),
            None => format!(
                "{key}: pullRequests(headRefName: {}, first: 5, orderBy: {{field: CREATED_AT, direction: DESC}}) {{ nodes {{ {fields} }} }}",
                serde_json::to_string(b)?
            ),
        });
        keys.insert(key, id.clone());
    }
    let query = format!(
        "query {{ repository(owner: {}, name: {}) {{ {} }} }}",
        serde_json::to_string(owner)?,
        serde_json::to_string(repo)?,
        parts.join(" ")
    );
    Ok((query, keys))
}

/// One GraphQL request for every (id, branch), PRs by id out. Same-repo
/// PRs only, unless asked for by number. Retries what may pass on a second
/// try; a missing login, a spent rate limit or no network fail at once.
pub(crate) fn lookup_prs(
    root: &Path,
    owner: &str,
    repo: &str,
    asks: &[(String, String)],
) -> Result<BTreeMap<String, Pr>> {
    if asks.is_empty() {
        return Ok(BTreeMap::new());
    }
    let (query, keys) = prs_query(owner, repo, asks)?;
    let mut last = String::new();
    for attempt in 0..3 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(500 << attempt));
        }
        let out = run_within(
            Command::new("gh")
                .current_dir(root)
                .args(["api", "graphql", "-f", &format!("query={query}")]),
            GH_TIMEOUT,
        )
        .context("running gh")?;
        let Some(out) = out else {
            bail!("GitHub didn't answer within {}s", GH_TIMEOUT.as_secs());
        };
        if out.status.success() {
            let v: serde_json::Value = serde_json::from_slice(&out.stdout)?;
            return Ok(parse_prs(&v, &keys));
        }
        last = String::from_utf8_lossy(&out.stderr).trim().to_string();
        match gh_failure(&last) {
            GhFailure::Other => continue,
            GhFailure::RateLimited => bail!("{}", rate_limit_message(root)),
            f => bail!("{}", f.message()),
        }
    }
    bail!("{last}")
}

#[derive(Debug, PartialEq, Eq)]
enum GhFailure {
    NotLoggedIn,
    RateLimited,
    Offline,
    Other,
}

impl GhFailure {
    fn message(&self) -> &'static str {
        match self {
            Self::NotLoggedIn => "`gh` is not logged in to GitHub: run `gh auth login`",
            Self::RateLimited => "GitHub's API rate limit is used up",
            Self::Offline => "can't reach GitHub (offline?)",
            Self::Other => "gh failed",
        }
    }
}

/// What a failed `gh` call says went wrong, from its stderr.
fn gh_failure(stderr: &str) -> GhFailure {
    let s = stderr.to_lowercase();
    if s.contains("rate limit") {
        GhFailure::RateLimited
    } else if s.contains("gh auth login") || s.contains("http 401") || s.contains("bad credentials") {
        GhFailure::NotLoggedIn
    } else if [
        "no such host",
        "could not resolve",
        "network is unreachable",
        "dial tcp",
        "connection refused",
        "i/o timeout",
        "tls handshake timeout",
        "error connecting to",
    ]
    .iter()
    .any(|m| s.contains(m))
    {
        GhFailure::Offline
    } else {
        GhFailure::Other
    }
}

/// The rate limit message, with when it resets if GitHub says.
fn rate_limit_message(root: &Path) -> String {
    let base = GhFailure::RateLimited.message();
    let reset = run_within(
        Command::new("gh")
            .current_dir(root)
            .args(["api", "rate_limit", "--jq", ".resources.graphql.reset"]),
        Duration::from_secs(5),
    )
    .ok()
    .flatten()
    .filter(|o| o.status.success())
    .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse::<u64>().ok());
    match reset {
        Some(at) => format!("{base}; it resets in {}", resets_in(at, now_unix())),
        None => base.to_string(),
    }
}

fn resets_in(at: u64, now: u64) -> String {
    let mins = at.saturating_sub(now).div_ceil(60);
    if mins <= 1 {
        "a minute".into()
    } else {
        format!("{mins} minutes")
    }
}

/// Runs `cmd` with its output captured; None when it outlives `limit`
/// (then it is killed).
fn run_within(cmd: &mut Command, limit: Duration) -> std::io::Result<Option<std::process::Output>> {
    use std::io::Read;
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    // Read both pipes while waiting: a big answer would fill one and stall gh.
    let pipe = |r: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = vec![];
            if let Some(mut r) = r {
                let _ = r.read_to_end(&mut buf);
            }
            buf
        })
    };
    let out = pipe(child.stdout.take().map(|p| Box::new(p) as _));
    let err = pipe(child.stderr.take().map(|p| Box::new(p) as _));
    let deadline = std::time::Instant::now() + limit;
    let status = loop {
        if let Some(st) = child.try_wait()? {
            break st;
        }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    Ok(Some(std::process::Output {
        status,
        stdout: out.join().unwrap_or_default(),
        stderr: err.join().unwrap_or_default(),
    }))
}

fn parse_prs(v: &serde_json::Value, keys: &BTreeMap<String, String>) -> BTreeMap<String, Pr> {
    let mut out = BTreeMap::new();
    let repo = &v["data"]["repository"];
    for (key, clone) in keys {
        let node = &repo[key];
        // pullRequest(number) is one object, asked for explicitly (forks count);
        // pullRequests by branch name is a newest-first list where a fork's
        // branch of the same name is someone else's work.
        let candidates: Vec<&serde_json::Value> = match node["nodes"].as_array() {
            Some(list) => list.iter().filter(|n| n["isCrossRepository"] != true).collect(),
            None if node.is_object() => vec![node],
            None => vec![],
        };
        let pr = candidates.into_iter().find_map(|n| {
            Some(Pr {
                number: n["number"].as_u64()? as u32,
                state: match n["state"].as_str()? {
                    "MERGED" => PrState::Merged,
                    "OPEN" => PrState::Open,
                    _ => PrState::Closed,
                },
                head_oid: n["headRefOid"].as_str()?.to_string(),
                title: n["title"].as_str().unwrap_or_default().to_string(),
                url: n["url"].as_str().unwrap_or_default().to_string(),
                attention: crate::attention::from_graphql(n),
            })
        });
        if let Some(pr) = pr {
            out.insert(clone.clone(), pr);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_both_query_shapes_and_skips_forks() {
        let v = serde_json::json!({"data": {"repository": {
            "c0": {"nodes": [
                {"number": 9, "state": "OPEN", "headRefOid": "f", "title": "fork", "url": "", "isCrossRepository": true},
                {"number": 7, "state": "MERGED", "headRefOid": "abc", "title": "t", "url": "u", "isCrossRepository": false}
            ]},
            "c1": {"number": 12, "state": "CLOSED", "headRefOid": "def", "title": "x", "url": "", "isCrossRepository": false},
            "c2": {"nodes": []}
        }}});
        let keys: BTreeMap<_, _> = [("c0", "a"), ("c1", "b"), ("c2", "c")]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        let prs = parse_prs(&v, &keys);
        assert_eq!(prs["a"].number, 7);
        assert_eq!(prs["a"].state, PrState::Merged);
        assert_eq!(prs["b"].state, PrState::Closed);
        assert!(!prs.contains_key("c"));
    }

    #[test]
    fn one_query_for_every_branch_with_aliases() {
        let asks = [
            ("a".to_string(), "feat/x".to_string()),
            ("worktree:/w".to_string(), "pr/42".to_string()),
            ("b".to_string(), "fix \"q\"".to_string()),
        ];
        let (q, keys) = prs_query("acme", "app", &asks).unwrap();
        assert!(q.starts_with(r#"query { repository(owner: "acme", name: "app") { "#));
        assert!(q.contains(r#"c0: pullRequests(headRefName: "feat/x", first: 5"#));
        assert!(q.contains("c1: pullRequest(number: 42) {"));
        assert!(q.contains(r#"c2: pullRequests(headRefName: "fix \"q\"""#));
        assert_eq!(q.matches("repository(").count(), 1);
        assert_eq!(keys["c1"], "worktree:/w");
        assert_eq!(keys.len(), 3);
    }

    #[test]
    fn a_recorded_answer_maps_back_to_its_asks() {
        let asks = [
            ("x".to_string(), "feat/x".to_string()),
            ("y".to_string(), "pr/7".to_string()),
        ];
        let (_, keys) = prs_query("o", "r", &asks).unwrap();
        let v = serde_json::json!({"data": {"repository": {
            "c0": {"nodes": [{"number": 3, "state": "MERGED", "headRefOid": "aa", "title": "x", "url": "", "isCrossRepository": false,
                "reviewDecision": null, "mergeable": "UNKNOWN"}]},
            "c1": {"number": 7, "state": "OPEN", "headRefOid": "bb", "title": "y", "url": "", "isCrossRepository": true}
        }}});
        let prs = parse_prs(&v, &keys);
        assert_eq!((prs["x"].number, &prs["x"].state), (3, &PrState::Merged));
        assert_eq!((prs["y"].number, &prs["y"].state), (7, &PrState::Open));
    }

    #[test]
    fn gh_failures_say_what_to_do() {
        use GhFailure::*;
        let cases = [
            (
                "To get started with GitHub CLI, please run:  gh auth login",
                NotLoggedIn,
            ),
            (
                "HTTP 401: Bad credentials (https://api.github.com/graphql)",
                NotLoggedIn,
            ),
            ("GraphQL: API rate limit exceeded for user ID 1.", RateLimited),
            ("error connecting to api.github.com", Offline),
            (
                "Post \"https://api.github.com/graphql\": dial tcp: lookup api.github.com: no such host",
                Offline,
            ),
            ("HTTP 502: Bad Gateway", Other),
        ];
        for (stderr, want) in cases {
            assert_eq!(gh_failure(stderr), want, "{stderr}");
        }
        assert_eq!(resets_in(1_000 + 30, 1_000), "a minute");
        assert_eq!(resets_in(1_000 + 14 * 60 + 5, 1_000), "15 minutes");
    }

    #[test]
    fn a_slow_command_is_cut_off() {
        let t = std::time::Instant::now();
        let out = run_within(Command::new("sleep").arg("5"), Duration::from_millis(200)).unwrap();
        assert!(out.is_none());
        assert!(t.elapsed() < Duration::from_secs(2));
        let out = run_within(Command::new("echo").arg("hi"), Duration::from_secs(5))
            .unwrap()
            .unwrap();
        assert_eq!(out.stdout, b"hi\n");
    }

    #[test]
    fn progress_reads_as_a_line() {
        assert_eq!(
            CheckProgress::GitHub { branches: 1 }.describe(),
            "asking GitHub about 1 branch"
        );
        assert_eq!(
            CheckProgress::Local { done: 5, total: 9 }.describe(),
            "checking 9 merged clones for changes, 5 of 9"
        );
    }
}
