# rithub-limits

RIT-OPS / owner correction #3 ("every push and rate limit shown in the UI
before it is hit", `plans/LEADER-RITHUB.md`). A real, live-queried page and
settings banner showing each signed-in account's commits today (vs. the
2,000/day account cap) and its busiest single repo's pushes today (vs. the
500/day per-repo cap) -- the exact two numbers `plans/legal/rithub/
pricing.html`'s "Built for agent-volume commits" note already publishes,
which had no live counter behind them before this service. Both caps are
env-overridable. Pro accounts show "unlimited."

This service never blocks, throttles, or queues a push. It only reads real
numbers from the engine's own Postgres (`docker exec psql`, same read-only
pattern as `apps/rithub-outage-protect/src/githubToken.mjs`) and the real
Pro/Free entitlement file `rithub-lifecycle` already writes
(`apps/rithub-billing/src/proStatus.mjs`, copied verbatim). No account
action of any kind is automated here, matching the owner's standing rule
that high commit/push volume must never trigger suspension.

- `GET /limits` — the full page (session-gated, same redirect-to-login
  pattern as `/protect`/`/export`).
- `GET /limits/status` — JSON for the page's own 15s poll and the
  `/user/settings/*` banner (`apps/rithub-server/custom/templates/custom/header.tmpl`).
- `GET /limits/health` — liveness only.

pm2, port 3369, bound to `127.0.0.1`. Public at `https://rithub.dev/limits*`
via Caddy's `handle /limits*` block (before the engine's own catch-all
`reverse_proxy`), same pattern as every other small `rithub-*` service on
this box.
