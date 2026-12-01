# rithub-outage-protect (RIT-ACT)

GitHub outage insurance. One click adds a real engine-side push-mirror from every
one of a signed-in user's Rithub repos that was imported from GitHub, back
to that same GitHub repo. GitHub itself has no equivalent outbound mirror.

Every GitHub-imported Rithub repo is already a pull mirror (GitHub -> Rithub,
set at import time by `apps/gitea/scripts/lib/bulk-migrate.sh`). This adds
the other direction: Rithub -> GitHub, so a push made straight to Rithub
during a GitHub outage, flagged-account lockout, or any other reason GitHub
is unreachable lands back on GitHub once GitHub is reachable again -- the engine
retries a push-mirror sync on its own interval until it succeeds.

- `GET /protect` — the one-click page (requires a signed-in Rithub session).
- `POST /protect/enable` — body `{ githubToken }` (optional if the account
  already has a stored GitHub OAuth token from signing up via "Continue with
  GitHub" while that was enabled). Never persists the token: it's handed
  straight to the engine's own push-mirror API, which stores and encrypts it.
- `GET /protect/status` — last run for the signed-in user.
- `GET /protect/health`.

Served behind Caddy at `https://rithub.dev/protect*`, pm2-managed on
`127.0.0.1:3355`, same shape as `apps/rithub-billing`.
