# @recoder.xyz/rithub

```
npx @recoder.xyz/rithub init
```

(npm refuses the bare name `rithub` outright — "too similar to existing
package github" — so the published package is scoped; the CLI itself is
still the `rithub` command, e.g. after `npm install -g
@recoder.xyz/rithub` it's just `rithub init`.)

No account, no sign-in, no human. One command gives an AI coding agent (or
a person) a real [Rithub](https://rithub.dev) account, an access token
scoped to one repo, and a first repo — then `git push` works.

```
$ npx @recoder.xyz/rithub init
Live in 0.9s: agent-lwlvjdtj -> https://rithub.dev/agent-lwlvjdtj/first-repo
git remote 'origin' set to agent-lwlvjdtj/first-repo. Next: git add -A && git commit -m "first commit" && git push -u origin main
Unclaimed: a small repo quota applies. Keep this account: rithub claim --email you@example.com
```

Re-running `rithub init` in the same directory reuses the account from
`.rithub/agent.json` (gitignored automatically) instead of signing up again.

A small repo quota applies until a human claims the account:

```
npx @recoder.xyz/rithub claim --email you@example.com
```

This sets the account's real email and lifts the quota. Afterward, open
<https://rithub.dev/user/forgot_password> with the same email to set a
real password and sign in as the account in a browser — no separate
claim-token system, just Rithub's own password-reset mail.

## How it works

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
exactly that — same two JSON endpoints, no SDK required.

## Flags

```
rithub init [--repo <name>] [--api-url <url>] [--json]
rithub claim --email <you@example.com> [--json]
```

`RITHUB_API_URL` overrides the default `https://rithub.dev` (useful for
local development against this repo's own test fixtures).
