# 2026-12-18 RIT: full-history secret scan — archived Rust forge + Rust git engine

Phase 0 of `plans/2026-12-17-RIT-rust-oss-agent-forge-plan.md`, scoped to the two archived
crates named there: `archive/rust-forge-not-deployed/rithub/` and
`archive/rust-forge-not-deployed/rit/` (previously `apps/rithub/` and `apps/rit/` before the
2026-11-28 archive move, commit `fc3301b1`).

## What was scanned

Full repo history (`git log --all`), restricted to every commit that ever touched either the
old or the current path of each crate:
`apps/rit apps/rithub archive/rust-forge-not-deployed/rit archive/rust-forge-not-deployed/rithub`.

- 28 commits matched that path set (confirmed with `git log --oneline --all -- <paths>`).
- Tool: `gitleaks detect` v8.30.1 (installed via Homebrew), run with
  `--log-opts="--all -- apps/rit apps/rithub archive/rust-forge-not-deployed/rit archive/rust-forge-not-deployed/rithub"`,
  default ruleset, `--redact=100` (no secret values ever printed to logs/report).
  - Result: **27 commits scanned (one commit on the path list had no diff against it after
    de-duplication with `--all`), 0 leaks found.**
- Supplement: a manual regex sweep (private-key headers, AWS keys, GitHub/Slack/OpenAI-style
  tokens, `postgres://`/`mongodb://` URIs with embedded credentials) over the **current
  working tree** of both crates, and a repo-history search (`git log --all --diff-filter=A
  --name-only`) for ever-added files named like `.env*`, `*.pem`, `id_rsa*`, `id_ed25519*`,
  `credentials*`, `*.key`, `*.p12`, `*.pfx` under either the old or current paths.
  - Result: 0 secret-filename additions in history. 2 regex hits in the current tree, both
    reviewed and confirmed **not secrets** (see below).

## Findings

| # | Path | Commit / state | Type | Verdict |
|---|------|------|------|---------|
| 1 | `rithub/README.md` (local-dev quick-start section) | current tree, HEAD | `postgres://` URI pattern | False positive — placeholder dev credential (`rithub:rithub@localhost:55432`), not a real secret. Not flagged by gitleaks. |
| 2 | `rithub/crates/rithub-server/src/ssh.rs` | current tree, HEAD | string literal matching a PEM header (`-----BEGIN PRIVATE KEY-----`) | False positive — it is a doc-comment describing the PKCS8 format the code writes/reads, not an embedded key. Not flagged by gitleaks. |

No gitleaks hits, no real secret values, no committed key/credential files anywhere in either
crate's full history (old `apps/` paths or current `archive/` paths).

## Remediation

Nothing to remove: no live secrets were found in the current tree, so there is nothing to
strip and no history rewrite is needed for this slice.

**If secrets had been found**, the commits that would have needed a history rewrite (and so
were explicitly *not* rewritten here, per this task's rule against history rewrites) are the
28 commits listed by:
```
git log --oneline --all -- apps/rit apps/rithub archive/rust-forge-not-deployed/rit archive/rust-forge-not-deployed/rithub
```
A real finding would need `git filter-repo` (or BFG) across that full commit range, on both the
pre-archive paths (`apps/rit`, `apps/rithub`) and the post-archive paths
(`archive/rust-forge-not-deployed/rit`, `archive/rust-forge-not-deployed/rithub`), plus a
force-push and secret rotation — none of that was required or performed.

## Not done / out of scope for this slice

- The plan's other Phase 0 bullet ("remove old-engine names and the run-it-yourself wording,
  done when grep finds 0 banned words") was not actioned here — this task was scoped to the
  secret scan only. The README's `docker run` / "Run it" quick-start section (local-dev only)
  would be the place to apply that pass.
- Phases 1–3 of the plan (agent accounts, PR-triage agent, open-source launch) are untouched.
