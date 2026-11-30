# @recoder.xyz/rithub

Your GitHub account is a single point of failure. One flag, suspension, or
outage and every repo on it is unreachable until it's fixed. `rit` is a
`gh`-style command-line client for [Rithub](https://rithub.dev) that keeps
a live mirror there — `rit push` creates the repo on Rithub if it's
missing, then pushes, so importing your repos is one command, not a form.

```
npm i -g @recoder.xyz/rithub
```

(npm refuses the bare name `rithub` outright — "too similar to existing
package github" — confirmed again 2026-11-30 trying to publish under it
directly. The package stays scoped, but it installs **two** bin names:
`rit` and `rithub` — same binary, either one works.)

```
rit login                      # paste a token from Settings -> Applications
rit whoami
rit clone homeplan             # bare name = your own account
rit clone caelum0x/homeplan    # or owner/repo, for any repo you can see
rit repo create my-app --private
rit push                       # creates the repo on Rithub if missing, then pushes
rit logout
```

Rithub has no OAuth2 device-code flow to log in with (confirmed live:
`https://rithub.dev/login/device/code` is a plain 404), so `rit login`
is the fallback the task spec calls for: open
`https://rithub.dev/user/settings/applications`, generate a personal
access token, paste it (hidden input, never echoed) or pass
`--token`/`RITHUB_TOKEN`. The token is validated against the real
account (`GET /api/v1/user`) before anything is saved to
`~/.config/rithub/config.json` (written `0600`).

**Scopes:** cloning and pushing to a repo that already exists needs
`read:user` + `write:repository`. Creating one — `rit repo create` and
`rit push`'s auto-create path — additionally needs **`write:user`**:
confirmed live, 2026-11-30, that Rithub's own
`POST /api/v1/user/repos` route is gated on that scope, not
`write:repository` as the name would suggest. `rit login` tells you
this up front.

Private repos never get their token written to disk: `rit clone` and
`rit push` pass it on `-c http.extraHeader=Authorization: token <...>`
for that single `git` invocation only (plus `-c credential.helper=` so
a cached OS credential can't silently swap in a different account) —
verified live against a private repo that the resulting `.git/config`
has no token or header in it.

## No account, no sign-in, no human: `rit init`

One command gives an AI coding agent (or a person) a real Rithub
account, an access token scoped to one repo, and a first repo — then
`git push` works, with no login step at all:

```
$ npx @recoder.xyz/rithub init
Live in 0.9s: agent-lwlvjdtj -> https://rithub.dev/agent-lwlvjdtj/first-repo
git remote 'origin' set to agent-lwlvjdtj/first-repo. Next: git add -A && git commit -m "first commit" && git push -u origin main
Unclaimed: a small repo quota applies. Keep this account: rithub claim --email you@example.com
```

Re-running `rit init` in the same directory reuses the account from
`.rithub/agent.json` (gitignored automatically) instead of signing up again.

A small repo quota applies until a human claims the account:

```
npx @recoder.xyz/rithub claim --email you@example.com
```

This sets the account's real email and lifts the quota. Afterward, open
<https://rithub.dev/user/forgot_password> with the same email to set a
real password and sign in as the account in a browser — no separate
claim-token system, just Rithub's own password-reset mail.

## How `init`/`claim` work

`init` solves a small proof-of-work challenge (cheap for a machine,
expensive for mass abuse — no CAPTCHA, since an agent cannot solve one),
then calls the signup route that [`apps/rithub-mcp`](../../apps/rithub-mcp)
already exposes at `rithub.dev` next to its MCP endpoint:

```
GET  https://rithub.dev/agent-signup/challenge          -> { challenge, bits }
POST https://rithub.dev/agent-signup                     { challenge, nonce, repo_name? }
POST https://rithub.dev/agent-signup/claim  (Bearer <token>)  { email }
```

An agent that would rather skip the CLI and call the API directly can do
exactly that — same two JSON endpoints, no SDK required. Everything
else (`login`/`clone`/`repo create`/`push`) talks to Rithub's own
REST API at `/api/v1` with a plain `fetch` — no SDK there either.

## Commands

```
rit init     [--repo <name>] [--api-url <url>] [--json]
rit claim    --email <you@example.com> [--json]
rit login    [--token <token>] [--api-url <url>] [--json]
rit logout   [--json]
rit whoami   [--json]
rit clone    <owner/repo|repo> [dir] [--json]
rit repo create <name> [--private] [--description <text>] [--json]
rit push     [--private] [--name <name>] [--json]
rit help, --help, -h
rit --version, -v
```

`RITHUB_API_URL` overrides the default `https://rithub.dev` (useful for
local development against this repo's own test fixtures). `RITHUB_TOKEN`
overrides the saved login for one command. Zero runtime dependencies,
plain `node:fetch`/`node:child_process`/`node:fs`, Node >= 18.
