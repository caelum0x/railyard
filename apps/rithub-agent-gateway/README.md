# rithub-agent-gateway

Server-side enforcement for agent push approval (RIT-ACT gap 1, 2026-12-01).
Before this service existed, the hold logic that stops an agent-session
force-push/branch-delete/protected-branch push lived ONLY client-side in
`rit push`/`rit branch delete` (`packages/rithub-cli/src/push-approval.mjs`)
-- a raw `git push`/`git push --force`, made with the same credential but
bypassing `rit` entirely, landed directly. This service closes that: it
sits in front of exactly one real git-smart-HTTP route,
`POST /{owner}/{repo}(.git)/git-receive-pack`, and holds any such push made
with a token the server already knows is agent-session-attributed.

## How a token becomes "agent-session-attributed"

The wire protocol (HTTP Basic/`token`/`Bearer` auth on a `git push`) cannot
distinguish a human's PAT from an agent's -- both are ordinary Rithub
access tokens. So `rit` tells the server itself: every `rit` command, when
`RITHUB_AGENT_SESSION_ID` is set, calls
`POST /approvals/api/agent-session/mark` (added to `apps/rithub-approvals`,
`src/agentSessionTokens.mjs`) with that token as the bearer -- only a
SHA-256 hash of the token is ever stored. This gateway reads that same
ledger (`src/agentLedger.mjs`, read-only, same `RITHUB_APPROVALS_DATA_DIR`)
on every `git-receive-pack` request. An unmarked token (every human PAT,
and an agent token that has never once run a marking `rit` command) is
treated as human -- zero behavior change.

## What gets held

Same semantics as `rit push`'s own `protectedBranches` check: a push whose
target is a branch **delete**, or whose target is a **protected branch**
(the repo's own default branch, or `main`/`master`, or
`RITHUB_PROTECTED_BRANCHES`) is held -- regardless of whether the client
passed `--force` (the wire protocol carries no such flag to inspect).

- A branch delete is never forwarded to the engine at all -- the approval
  is registered directly and the delete never happens until a human
  approves it.
- A push is relayed to the engine with ONE pkt-line rewritten: the target
  ref becomes `refs/pending/<id>` (the exact same unprotected staging ref
  `rit push`'s own `stageHeldPush` uses) instead of the real branch, and
  the declared old-rev becomes all-zero (new ref). The packfile bytes
  themselves are never parsed or modified -- only this one header line is,
  matching the architecture's "the proxy only inspects/rewrites refs, it
  never re-implements pack-writing" rule
  (`plans/rithub-docs/architecture/00-overview.md` §3).
- The approval this creates/confirms uses `apps/rithub-approvals`'s own
  `/approvals/api/create` route (same ledger, same lock, same code path
  `rit push` itself calls) -- an approval made this way is indistinguishable
  from one the CLI would have made, and lands with exactly the approving
  human's own permissions, same as every other approval.
- The git client gets back a real, synthesized `git-receive-pack` result:
  `ng refs/heads/<branch> held for approval, see <url>` -- so `git push`
  itself prints the hold reason and exits non-zero, same as any other
  server-side rejection.

Everything else -- info/refs, git-upload-pack (clone/fetch), the web UI,
every REST API route, every human push, and an agent-session push to a
non-protected branch -- is a pure byte-for-byte reverse proxy to the real
engine. No parsing, no buffering, no behavior change.

## Push-rate cap (2026-12-03)

LEADER-RITHUB idea #2, "No-Volume-Ban Push Gateway": published caps
(`apps/rithub-limits`, `/limits`) were only ever DISPLAYED, never
enforced on an individual agent token -- a runaway/compromised agent
session could push without limit. `src/pushCapLedger.mjs` tracks a
rolling-1-hour push count per agent-session-attributed token (SHA-256
hash only, never the raw token, same stance as `agentLedger.mjs`). A
token's `(N+1)`th ordinary push within an hour (default cap 500,
`RITHUB_AGENT_PUSH_CAP_PER_HOUR`) is **held for approval**, exactly like a
force-push/protected-branch push -- never suspended, never hard-blocked.
It lands as a normal, non-force push the moment a human approves it. Only
a single-ref, branch-ref, non-delete push is counted or capped (same
scope as everything else in this file) -- a tag push or a multi-ref push
is never counted. Fails open: any internal error in the ledger (disk,
lock timeout) allows the push rather than ever holding or breaking a push
over a bug in this governance feature.

Idea #6 ("Agent Token Scoped Caps Dashboard") shipped 2026-12-03: a signed-
in human can set a per-token cap (10..5000/hour) at
`/user/settings/applications`, stored in `apps/rithub-approvals/src/
agentSessionTokens.mjs`'s own mark record (`capPerHour`). This service
reads that override off the same `mark` it already fetches from
`agentLedger.mjs` and passes it into `recordPushAndCheckCap` in
`bin/start.mjs` -- no override set (the common case) falls back to the
same global `RITHUB_AGENT_PUSH_CAP_PER_HOUR` default as before. See
`plans/legal/rithub/no-suspension.html` (served at
`https://rithub.dev/policy/no-suspension`) for the published statement of
what this file enforces.

## Known boundary (not closed this pass)

A raw `git push --force` by an agent-session token to a **non-protected**
branch is not held (the wire protocol has no "this was `--force`" bit to
read; true force/non-fast-forward detection needs either walking the
incoming packfile's ancestry or the engine's own `pre-receive` hook
calling back into a hold-check -- the `agent-gateway` Go service the
architecture doc describes, a larger, separate build,
`plans/rithub-docs/architecture/00-overview.md` §9 Phase 2). The two real,
closed cases are exactly the two described in the task this service
shipped for: a force-push/plain-push to a protected branch, and a branch
delete.

## Deploy

Same convention as `rithub-approvals`/`rithub-device-auth`: rsync this
directory to `/home/deploy/apps/rithub-agent-gateway` on `railyard-box`,
`pm2 start ecosystem.config.cjs`, add the Caddy `handle` block (matches
`method POST` + `path_regexp ^/[^/]+/[^/]+(\.git)?/git-receive-pack$`)
routing to `127.0.0.1:3363`, placed before the engine's own catch-all
`reverse_proxy 127.0.0.1:3350`, then `caddy reload`.
