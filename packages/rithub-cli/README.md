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
`https://rithub.dev/login/device/code` is a plain 404 -- a real device
flow needs a server-side route that doesn't exist yet; see "Server change
this would need" below). `rit login` with no `--token` falls back to
opening `https://rithub.dev/user/settings/applications` in the real
browser (best-effort -- still prints the URL either way) and reading a
pasted personal access token back, hidden input, never echoed. The token
is validated against the real account (`GET /api/v1/user`) before
anything is saved to `~/.config/rithub/config.json` (written `0600`).

That prompt only happens at a real TTY. Run `rit login` with no
`--token`/`RITHUB_TOKEN` from a non-interactive session -- an agent, CI,
anything with stdin open but nobody there to answer it -- and it fails
immediately with a clear message instead of hanging forever (confirmed
live, 2026-11-30/12-01, that the previous version could hang
indefinitely on exactly that stdin shape):

```
rit login: not an interactive terminal -- pass a token instead of pasting
one: `rit login --token <token>` or `RITHUB_TOKEN=<token> rit login`.
Get one at https://rithub.dev/user/settings/applications.
```

`rit clone <owner/repo>` while signed out, on a repo that's either
private or doesn't exist, says so plainly instead of a bare "not found"
and exits non-zero:

```
rit clone: not signed in, and caelum0x/afterbeat was not found while
signed out -- if it's private, run `rit login` first (or set
RITHUB_TOKEN), then retry
```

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

The original surface (unchanged):

```
rit init     [--repo <name>] [--api-url <url>] [--json]
rit claim    --email <you@example.com> [--json]
rit login    [--token <token>] [--api-url <url>] [--json]
rit logout   [--json]
rit whoami   [--json]
rit clone    <owner/repo|repo> [dir] [--json]
rit push     [--private] [--name <name>] [--json]
rit help, --help, -h
rit --version, -v
```

The full `gh`-parity surface added on top of it, every command taking
`--repo <owner/name>` to override inferring the repo from the current
directory's git remote, and `--json` for machine-readable output:

| Command | Subcommands |
| --- | --- |
| `rit repo` | `create <name> [--private] [--description <t>]`, `list [owner]`, `view <owner/repo\|repo>`, `fork <owner/repo>`, `delete <owner/repo> --confirm`, `rename <owner/repo> <new-name>`, `edit <owner/repo> [--description <t>] [--private\|--public]`, `archive <owner/repo> [--unarchive]`, `sync <git-url> [--name <n>] [--private]`, `sync-now <owner/repo>`, `import <git-url> [--name <n>] [--private]` |
| `rit issue` | `list [--state open\|closed\|all] [--search <q>]`, `create --title <t> [--body <t>]`, `view <n>`, `close <n>`, `reopen <n>`, `edit <n> [--title <t>] [--body <t>]`, `comment <n> --body <t>` |
| `rit change` (alias `rit pr`) | `list [--state ...]`, `create --title <t> [--head <b>] [--base <b>] [--body <t>]`, `view <n>`, `checkout <n>`, `diff <n>`, `merge <n> [--squash\|--rebase] [--delete-branch]`, `close <n>`, `comment <n> --body <t>`, `review approve <n> [--body <t>]` |
| `rit release` | `list`, `create <tag> [--title <t>] [--notes <t>] [--draft] [--prerelease] [--asset <path>]...`, `view <tag>`, `delete <tag>` |
| `rit branch` | `list`, `delete <name>`, `protect <name> [--required-approvals <n>]` |
| `rit label` | `list`, `create <name> --color <hex> [--description <t>]` |
| `rit milestone` | `list`, `create <title> [--description <t>] [--due <date>]` |
| `rit key` | `list`, `add <title> <key-or-path> [--read-only]` (account SSH keys) |
| `rit secret` | `list`, `set <NAME> <value>` (repo Actions secrets -- values are write-only) |
| `rit webhook` | `list`, `create --url <url> [--events a,b] [--secret <t>]` |
| `rit org` | `list`, `view <org>` |
| `rit user` | `view <username>` |
| `rit search` | `repos <query>`, `issues <query> [--type issues\|pulls] [--owner <o>]`, `code` (no server endpoint -- fails loudly, see below) |
| `rit status` | your assigned issues, open changes, and changes awaiting your review -- the one command not scoped to a single repo |
| `rit browse` | `[issue\|change <n>] [--print-url]` -- opens the repo/issue/change in the real browser, or just prints the URL |
| `rit api` | `<path> [--method <m>] [--field k=v]... [--input -\|@file]` -- raw authenticated request against `/api/v1`, like `gh api` |

`RITHUB_API_URL` overrides the default `https://rithub.dev` (useful for
local development against this repo's own test fixtures). `RITHUB_TOKEN`
overrides the saved login for one command. Zero runtime dependencies,
plain `node:fetch`/`node:child_process`/`node:fs`, Node >= 18.

### Scopes, found live (2026-12-01)

A token's scopes gate whole command groups, and the gate is stricter
than the names suggest -- confirmed against this server's own 403s while
building this, not assumed from the API docs:

- `read:repository` / `write:repository`: `repo`, `branch`, `secret`,
  `webhook`, `release`, and (surprisingly) `change`/`pr` itself --
  opening, viewing, diffing, checking out, and merging a change all
  worked with a token that had **no** issue scope at all.
- `read:issue` / `write:issue`: `issue`, `label`, `milestone`, `status`,
  and commenting on a `change` (Rithub's own PR comments reuse the issue
  comment endpoint, so they need the issue scope even though opening the
  PR itself didn't).
- `read:user` + `read:organization`: `org list`/`org view`.

The token this package was built and verified with
(`write:repository,write:user` only, confirmed via `rit whoami`'s own
account settings page) covers every `repo`/`branch`/`secret`/`webhook`/
`release`/`change` command end to end, but 403s on `issue`/`label`/
`milestone`/`status`/`change comment`/`org`. Generating a new token with
the broader scope list needs the real rithub.dev web session (password,
no API route creates a scoped token from an existing token) -- that part
is a standing owner-only step, not a CLI bug.

### `rit search code`

There is no code-search REST endpoint on this server (checked its own
`swagger.v1.json`, 2026-12-01 -- only repo/issue/user/org/team search
exist). `rit search code` says so and exits non-zero rather than
pretending to search and silently returning nothing.

## Server change this would need

A real browser/device sign-in (poll until approved, no pasted token) --
what `rit login` falls back from -- needs a device-authorization-grant
route added server-side (e.g. the standard `POST /login/oauth/device` +
`POST /login/oauth/token` pair with `device_code`/`user_code` polling).
That route doesn't exist on rithub.dev today; `rit login`'s browser +
paste flow is the closest equivalent until it does. Out of scope for
this package (server/API code is a different agent's lane).

## Design notes

`src/http.mjs` is the shared request helper for every command added in
this round (`issue`/`change`/`release`/`branch`/`label`/`milestone`/
`key`/`secret`/`webhook`/`org`/`user`/`search`/`status`/`browse`/`api`).
The original `login`/`clone`/`repo create`/`push` surface
(`src/auth.mjs`/`src/repo.mjs`/`src/init.mjs`) keeps its own small,
already-tested copy of the same JSON-call pattern rather than being
refactored to import it -- minimizing the diff to code that already had
passing tests and a careful token-handling writeup, rather than risking
a regression there for the sake of removing a few duplicated lines.

## Agent examples

```
# open a change from the current branch, wait for review, merge once approved
rit change create --title "fix: retry on 429" --base main --json
rit change merge 42 --squash --delete-branch --json

# triage: what needs this agent's attention right now, machine-readable
rit status --json

# anything this CLI doesn't have a dedicated command for yet
rit api /repos/caelum0x/scribase/commits --json
```
