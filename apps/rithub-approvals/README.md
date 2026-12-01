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

- `GET /approvals` -- web page (cookie session for chrome; paste a token to
  list/act on one repo's held pushes).
- `GET /approvals/api/list?owner=&repo=&status=` -- Bearer token required.
- `POST /approvals/api/create` -- `{owner, repo, action: "push"|"delete", branch, forced, reason, session_id, newrev}`.
- `POST /approvals/api/:id/confirm` -- `{newrev}` (action="push" only).
- `POST /approvals/api/:id/cancel` -- requester-only, `awaiting_push` only.
- `POST /approvals/api/:id/approve` / `.../deny` -- push/admin on the repo required.
- `GET /approvals/api/:id` -- detail.
- `GET /approvals/health`.

## Local dev

```
cd apps/rithub-approvals
RITHUB_BASE_URL=https://rithub.dev node bin/start.mjs
```

Needs a real `git` on PATH (used for every land/discard operation) and
network access to `RITHUB_BASE_URL`.
