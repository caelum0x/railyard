# rithub-evidence

LEADER-RITHUB Horizon-2 "changes" service, v1 slice. The Changes v1 panel
(`apps/rithub-server/custom/templates/custom/footer.tmpl`, live 2026-12-03)
honestly said it did not show "commands run / test output" because no
evidence service existed yet. This is that service: an authenticated API
an agent or CI run can `POST` real evidence to (a command, its exit code,
how long it took, and its truncated+redacted output) against a real
commit sha on a real repo, and the panel reads it back per-PR.

No automatic verification happens here -- this is **evidence a token
owner reported**, not independently-run CI. The panel always labels it
"reported by `<login>`", never "verified."

## Auth + write access

Every `POST` carries the reporter's own Rithub access token
(`Authorization: Bearer <token>` or `Authorization: token <token>`, same
header either form other `rit`-facing services here accept). The service
calls the real Rithub API with that token to resolve who it is and
whether they have push/admin on `owner/repo` (`src/rithubClient.mjs`) --
exactly the same "no stored admin credential, every write brings its own
token" design `apps/rithub-approvals` already uses, for the same reason:
the one safety property this service needs ("you can only post evidence
for a repo you can actually push to") only holds if the real permission
check runs against the real caller's own token, not a shared service
credential.

`GET` is more permissive by design (so the panel can render for every
visitor a PR page is already visible to): a public repo's evidence reads
with no credential at all; a private repo's evidence needs either a
bearer token or the browser's own same-origin Rithub session cookie
(forwarded to the engine's API the same way `apps/rithub-limits`'s
`src/ritSession.mjs` already does) to resolve real pull access. Either
way, a repo this caller cannot read resolves as a plain 404, never a 403
-- it must never leak whether a private repo exists.

## Secrets + bounds

- Output is redacted (`src/redact.mjs`, same deliberately-broad,
  offline, false-positive-tolerant patterns as the Changes v1 panel's own
  risk flags: AWS keys, PEM private key blocks, `key=value`-shaped
  secrets, GitHub/OpenAI-style tokens, `Authorization:` headers) **before**
  truncation, so a secret near the cut point can never survive a
  truncation-then-redact ordering bug.
- Output is then capped at `RITHUB_EVIDENCE_MAX_OUTPUT_BYTES` (default
  64 KiB), UTF-8-safe (never splits a multi-byte codepoint), with
  `output_truncated: true` recorded when it was cut.
- At most `RITHUB_EVIDENCE_MAX_PER_COMMIT` (default 50) entries are kept
  per commit, oldest dropped first.
- The whole per-repo file is capped at
  `RITHUB_EVIDENCE_MAX_REPO_FILE_BYTES` (default 10 MiB); if a write would
  exceed it, the globally-oldest entry across that repo's commits is
  dropped first, repeating until back under the cap (`src/store.mjs`).
- Writes are rate-limited per `(token owner, repo)` at
  `RITHUB_EVIDENCE_RATE_LIMIT_PER_MIN` (default 30/min), in-memory,
  resets on restart.

## Storage

Flat JSON, one file per repo (`<DATA_DIR>/<owner>/<repo>.json`), same
atomic `O_CREAT|O_EXCL` lock-file pattern as `apps/rithub-approvals`'s
`src/store.mjs` -- no sqlite/Postgres dependency for this first real pass,
matching every sibling `rithub-*` pm2 service's existing no-shared-package
convention. Nothing secret is ever written at rest (tokens are never
stored, only forwarded per-request) beyond the redaction already applied
to stored output.

## Routes

- `POST /evidence/api/:owner/:repo/commits/:sha` -- body
  `{command, exit_code, duration_ms, output, source?}`, bearer token
  required (push/admin on the repo). `source` is optional and defaults to
  `"manual"`; only `"manual"`, `"hook"`, and `"actions"` are accepted,
  anything else is treated as `"manual"`. Returns 201 with the stored
  (redacted, possibly truncated) entry.
- `GET /evidence/api/:owner/:repo/commits/:sha` -- latest evidence for one
  commit. Public repo: open. Private: bearer token or forwarded session
  cookie with real pull access, else 404.
- `GET /evidence/api/:owner/:repo/pulls/:number` -- convenience for the
  panel: resolves the PR's head + commit shas against the real repo, then
  returns up to 20 of the newest matching evidence entries across all of
  them. Same read-access rule as the commit route above.
- `GET /evidence/health` -- liveness only.

## Posting evidence automatically (2026-12-03)

Every entry above is **self-reported**: a human or agent ran a command and
told Rithub what happened. The real gap this closes: a real `git push`
should be able to trigger that on its own, with no CI service and no
later manual step.

**The proven, live path -- a git pre-push hook.**

```sh
rit evidence hook install
```

run once inside a checkout. It auto-detects a test command from
`package.json`/`Cargo.toml`/`go.mod`/`pyproject.toml` (or take `--command
"<cmd>"` to set one explicitly), saves it to `git config
rithub.evidenceCommand`, and writes a `.git/hooks/pre-push` script (or
whatever directory `core.hooksPath` points at). From then on, every real
`git push` from that checkout runs the configured command against the
commit being pushed and posts its real exit code/duration/output as
evidence tagged `source: "hook"` -- no CLI invocation, no CI, nothing
else to remember. A pre-push hook that already existed is preserved as
`pre-push.before-rit-evidence` and still runs (and still decides whether
the push itself is blocked); the evidence step never blocks a push on its
own account, matching Rithub's standing no-suspension-on-volume rule.
`rit evidence hook uninstall` removes it and restores whatever was there
before.

**A workflow step on the engine's own Actions runner -- documented, not
yet proven live.** The engine ships an Actions-compatible CI runner
already (see `/docs/ci-actions-compatibility` once published). A workflow
step with write access to the repo can post the same way `rit evidence
report` does, tagging the entry `source: "actions"` so the panel shows
"via CI workflow" instead of a bare login:

```yaml
- name: report evidence to Rithub
  run: npx --yes @recoder.xyz/rithub evidence report --source actions -- npm test
  env:
    RITHUB_TOKEN: ${{ secrets.RITHUB_TOKEN }}
```

This snippet is real (the `--source` flag and the server-side `source`
field both exist and are live) but this pass did not run it end to end on
a real Actions job -- the pre-push hook above is the path that's actually
proven live with a real push. Treat this one as the documented next step,
not a claim that it's been exercised.

## Posting evidence: one-line curl

```sh
TOKEN=<your rithub token>
OWNER=caelum0x REPO=my-repo SHA=$(git rev-parse HEAD)
START=$(date +%s%N)
OUTPUT=$(npm test 2>&1); CODE=$?
DURATION_MS=$(( ( $(date +%s%N) - START ) / 1000000 ))
curl -sS -X POST "https://rithub.dev/evidence/api/$OWNER/$REPO/commits/$SHA" \
  -H "Authorization: Bearer $TOKEN" -H "Content-Type: application/json" \
  --data-binary @- <<EOF
{"command":"npm test","exit_code":$CODE,"duration_ms":$DURATION_MS,"output":$(node -e 'process.stdout.write(JSON.stringify(require("fs").readFileSync(0,"utf8")))' <<< "$OUTPUT")}
EOF
```

Or, simpler, with the `rit` CLI (`packages/rithub-cli`, `rit evidence
report`, same auth as every other `rit` command):

```sh
rit evidence report -- npm test
```

runs `npm test` in the current checkout, captures its real exit code,
duration, and output, resolves `owner/repo` from the current directory's
git remote and the commit from `git rev-parse HEAD`, and posts it. See
`rit evidence help`.

## Local dev

```
cd apps/rithub-evidence
RITHUB_BASE_URL=https://rithub.dev node bin/start.mjs
```
