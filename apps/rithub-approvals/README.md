# rithub-approvals

Agent push approval (RIT-ACT, `plans/railyard.md` next-coding-queue item 3).
A push made with an agent-session token that is a **force-push**, a
**branch delete**, or a push to a **protected branch** is held here instead
of landing directly; a named human with push/admin on the repo approves it
(with their own token, `rit push approve <id>` or `https://rithub.dev/approvals`)
or denies it (`rit push deny <id>`). An approved push lands with exactly
the approving human's own permissions -- never a more-privileged stored
credential -- and a denied one never touches the target branch at all.

## Why no stored admin token

Every other small pm2 service on this box (`rithub-billing`,
`rithub-outage-protect`) holds `RITHUB_ADMIN_TOKEN` because it needs to act
on a user's behalf without that user handing over a credential per request.
This service is different on purpose: the whole safety property it exists
for ("an approval can never do more than the approving human could already
do by hand") only holds if the git push that actually lands a held change
is authenticated as that human, not as some more-privileged service
account. So every mutating route here takes the caller's own bearer token
and uses *that* for both the permission check and the real `git push`
(`src/gitOps.mjs`) -- nothing is stored at rest except the approval ledger
itself (`data/approvals.json`), which never contains a token.

## How a push gets held

1. `rit push` (agent session, `RITHUB_AGENT_SESSION_ID` set) detects the
   push needs approval and instead pushes the local commits to an
   unprotected staging ref, `refs/pending/<id>`, on the same repo -- a
   normal, always-allowed git push, never a bespoke transport.
2. It registers the pending approval (`POST /approvals/api/create`, then
   `POST /approvals/api/:id/confirm` once the staging push lands), which
   the server independently re-checks against the real remote ref before
   trusting it (`src/gitOps.mjs#remotePendingTip`).
3. A human runs `rit push approve <id>` (or denies it). Approve fetches the
   staged objects and re-pushes them onto the real target ref, with the
   approving human's own token; deny deletes the staging ref. Either way
   the target branch was never written to until a human said so.

Branch-delete holds skip the staging-ref dance entirely (nothing to stage
-- the delete intent *is* the full held action) and land via a normal
`DELETE /api/v1/repos/{owner}/{repo}/branches/{branch}` call using the
approving human's token.

## Routes

- `GET /approvals` -- web page, cookie session only (RIT-ACT gap 2, "no
  pasted tokens", 2026-12-01): shows a cross-repo "my pending approvals"
  inbox with one-click Approve/Deny, or a one-time "Authorize" link if
  this browser/account hasn't completed the real OAuth2 consent yet. No
  owner/repo fields, no token field, anywhere on the page.
- `GET /approvals/oauth/start` / `GET /approvals/oauth/callback` -- the
  one-time OAuth2 (PKCE, same real "Rit CLI" app `rit login` uses) round
  trip behind the page above (`src/ritOAuth.mjs`, `src/pkce.mjs`). The
  resulting token is stored encrypted at rest, keyed by login
  (`src/oauthTokenStore.mjs`) -- never sent to or stored in the browser.
- `GET /approvals/api/mine` / `POST /approvals/api/mine/:id/approve|deny`
  -- cookie-session-only equivalents of `list`/`approve`/`deny` below,
  used by the page above; `mine` has no owner/repo filter (every repo the
  signed-in human can push/admin, across the whole ledger).
- `POST /approvals/api/agent-session/mark` -- RIT-ACT gap 1 (server-side
  enforcement): `{session_id}`, Bearer token required. Called by every
  `rit` command when `RITHUB_AGENT_SESSION_ID` is set
  (`packages/rithub-cli/src/cli.mjs`) -- records that this exact token
  (hash only, `src/agentSessionTokens.mjs`) belongs to an agent session,
  so `apps/rithub-agent-gateway` can hold a RAW `git push` made with the
  same credential later, even one that never goes through `rit` at all.
- `GET /approvals/api/list?owner=&repo=&status=` -- Bearer token required
  (unchanged, still what `rit push list` calls).
- `POST /approvals/api/create` -- `{owner, repo, action: "push"|"delete", branch, forced, reason, session_id, newrev}`.
- `POST /approvals/api/:id/confirm` -- `{newrev}` (action="push" only).
- `POST /approvals/api/:id/cancel` -- requester-only, `awaiting_push` only.
- `POST /approvals/api/:id/approve` / `.../deny` -- Bearer token, push/admin on the repo required (unchanged, still what `rit push approve|deny` calls).
- `GET /approvals/api/:id` -- detail.
- `GET /approvals/health`.
- `GET /approvals/api/agent-tokens` -- cookie-session only. Every live
  mark belonging to the signed-in login, now including (idea #6,
  2026-12-03) `cap_per_hour` (the per-token override, `null` if unset),
  `effective_cap_per_hour` (override or the gateway's global default),
  and `pushes_this_hour` (live, read from `apps/rithub-agent-gateway`'s
  own ledger via `src/pushCapUsage.mjs`, read-only).
- `POST /approvals/api/agent-tokens/:shortId/revoke` -- cookie-session,
  scoped to the caller's own login.
- `POST /approvals/api/agent-tokens/:shortId/cap` -- cookie-session,
  scoped to the caller's own login, `{cap_per_hour}` 10..5000 (validated
  in `src/pushCapUsage.mjs`'s `validateCapPerHour`). Rendered as an
  editable field in `/user/settings/applications`'s "Agent tokens" panel.

## Local dev

```
cd apps/rithub-approvals
RITHUB_BASE_URL=https://rithub.dev node bin/start.mjs
```

Needs a real `git` on PATH (used for every land/discard operation) and
network access to `RITHUB_BASE_URL`.
