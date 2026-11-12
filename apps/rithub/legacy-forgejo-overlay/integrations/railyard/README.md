# rithub × railyard integration

`rithub` is a **fork of [Forgejo](https://forgejo.org)** (Go, AGPL) — the mature,
self-hostable GitHub alternative — rebranded and wired into the railyard stack.
This directory holds the railyard-specific customization: **billing** (paid
private repos / seats / usage via Rago + Mint) and **SSO** (OIDC against the
railyard identity provider).

> The bespoke Rust forge at `../../rit` and `../../rithub` is **untouched and
> preserved**. This is the "Cursor↔VSCode" fork model: adopt a proven base,
> customize the edges.

## What's in the box

| Path | What |
|------|------|
| `webhook-bridge/bridge.mjs` | Dependency-free Node receiver: verifies rithub webhook HMAC, maps forge events → Rago usage events, and settles Rago invoices via Mint. Runnable, real. |
| `app.ini.railyard.snippet` | `app.ini` sections for the OIDC client + webhook allow-list + branding. |
| `README.md` | This plan. |

## 1. Branding (done, config-level)

- `APP_NAME = rithub` in `app.ini` → site title, healthz `description`, page `<title>` all read "rithub" (verified).
- Custom logo: `custom/public/assets/img/logo.svg` + `favicon.svg` (rithub mark, added).
- Footer note: `custom/templates/custom/footer.tmpl` (added).
- **Deeper theming next steps:** full theme CSS goes in `custom/public/assets/css/theme-rithub.css` referenced via `[ui] THEMES`; email templates in `custom/templates/mail/`; every user-facing string can be overridden in `custom/options/locale/locale_en-US.ini`. Config-level brand is set; string-level fork is deliberately *not* done (avoid fork-bomb).

## 2. SSO / auth (done, real source registered)

Forgejo is an OIDC **client** out of the box. Point it at railyard identity:

- Enable auto-registration + claim mapping via `[oauth2_client]` (see snippet).
- Register the login source in the DB with `admin auth add-oauth` (see snippet
  for the exact command). In this environment the `railyard-id` OIDC source was
  created against a local discovery endpoint and now appears on `/user/login`
  as an `oauth2/railyard-id` button (source id 2, enabled — verified).
- **Group→role mapping:** `--admin-group railyard-admins` promotes members of
  that IdP group to rithub admins on login; `--group-team-map` can map IdP
  groups to org teams for automatic repo access.

## 3. Billing — Rago (usage/invoicing) + Mint (settlement)

**Model.** One railyard *org* on rithub == one **Rago customer**
(`external_customer_id = <org>`) with one subscription (`sub_<org>`) to a rithub
plan. Paid boundaries are metered as **Rago usage events** (Lago-compatible),
aggregated into invoices, and **settled in AIT by Mint**.

**Hook point = rithub webhooks → the bridge → Rago.** rithub fires a webhook on
every relevant action; the bridge (`bridge.mjs`) is the trust boundary:

1. Verifies the HMAC (`X-Forgejo-Signature`, sha256 of the raw body) — rejects
   forged calls with 401 (verified).
2. Maps the event to a Rago billable metric and `POST`s
   `RAGO_BASE_URL/api/v1/events` with `{ event: {...} }` (Rago's real
   Lago-compatible route, Bearer auth — confirmed in `apps/rago`).

| rithub webhook | Billable metric (`code`) | Meaning |
|----------------|--------------------------|---------|
| `repository` `created`+`private` | `rithub_private_repo` (+1) | paid private repo added |
| `repository` `deleted`+`private` | `rithub_private_repo` (-1) | private repo removed |
| `member` add/remove | `rithub_seat` | org seat count |
| `push` | `rithub_ci_push` | CI/compute metered per push |

**Settlement.** Rago aggregates events → invoice → fires `invoice.created` back
to the bridge (`/rago/invoice`), which moves AIT from the org's Mint account to
the platform account via `POST MINT_BASE_URL/v1/orders` (Mint's real route —
confirmed in `apps/mint`). Mint's signed, hash-linked receipt is the proof of
payment; no crypto/gas.

```
 rithub (Forgejo) --webhook/HMAC--> bridge.mjs --/api/v1/events--> Rago --invoice--> bridge.mjs --/v1/orders--> Mint (AIT)
```

**Quota enforcement (next step, not yet wired):** to *block* creating the Nth
private repo when unpaid, add a pre-action check calling
`GET Rago /customers/:org/lifetime_usage` (or an entitlements lookup) from a
small Forgejo middleware / a `pre-receive` hook. The webhook path meters
after-the-fact; the middleware path enforces before-the-fact. Metering (the
harder, event-shaped half) is implemented; enforcement is a documented follow-up.

## Run the bridge

```bash
# Metering bridge (forge webhook -> Rago usage -> Mint settlement)
cd integrations/railyard/webhook-bridge
RITHUB_WEBHOOK_SECRET=<secret on the rithub webhook> \
RAGO_BASE_URL=http://127.0.0.1:3000 RAGO_API_KEY=<rago key> \
MINT_BASE_URL=http://127.0.0.1:8080 MINT_API_KEY=<mint key> \
MINT_PLATFORM_ACCT=<treasury Mint acct> \
MINT_ORG_ACCT_MAP='{"<org-external-id>":"<org Mint acct>","<org2>":"<acct2>"}' \
node bridge.mjs
# Multi-tenant: each org settles from its OWN Mint account, resolved from the
# invoice's external_customer_id via MINT_ORG_ACCT_MAP. An unmapped org fails
# closed (settlement refused) so one org can never drain another's account.
# Single-tenant fallback: MINT_ORG_ACCT=<acct> MINT_ORG_ID=<that org's id>
# is honored ONLY for that one org (never as a catch-all default).
# Settlement only fires on FINALIZED, positive-total invoices (invoice.created/
# generated/finalized); drafts, voided, payment_failure and zero-total are skipped.
# then in rithub: Org Settings → Webhooks → add (org-level, so repo-create fires)
#   URL http://<bridge-host>:8091/forgejo/webhook, secret = RITHUB_WEBHOOK_SECRET
# and set app.ini [webhook] ALLOWED_HOST_LIST to include the bridge host.

# Quota guard (blocking half) — front the repo-create surface with it
cd ../quota-guard
PORT=8092 FORGE_BASE_URL=http://localhost:3210 FORGE_TOKEN=<rithub token> \
RAGO_BASE_URL=http://127.0.0.1:3000 RAGO_API_KEY=<rago key> \
node quota-guard.mjs
# clients create repos via POST :8092/orgs/:org/repos (it enforces then forwards)
```

Set `DRY_RUN=1` on the bridge to log the mapped billing calls without sending
them.

## Honest status

- **Built & ran:** rithub (Forgejo 16.0.x dev tip) backend compiled and boots on
  SQLite; org + private repo created via API; real `git clone`/`push` succeeded.
- **Rebrand:** APP_NAME=rithub live (title/healthz verified); logo + footer added.
- **SSO:** `railyard-id` OIDC source registered and shown on the login page.
- **Billing bridge:** runs, verifies HMAC, maps a real private-repo event to the
  exact Rago `/api/v1/events` payload; bad-signature → 401.

## Phase 2 — proven LIVE (real Rago + Mint, no DRY_RUN)

Local stack stood up: ephemeral Postgres (`:5433`), **rago-api** (`:3000`, real
Lago-port billing engine, 40 migrated tables), **mint-devserver** (`:8080`,
real ledger + auto-confirm funding ramp), the bridge (`:8091`, live), and the
quota-guard (`:8092`).

### Live billing chain (end-to-end)
1. `POST /api/v1/orgs/railyard/repos {private:true}` on rithub → the forge fired
   its `repository` webhook (org-level hook; loopback allowed via
   `webhook.ALLOWED_HOST_LIST`).
2. Bridge HMAC-verified the delivery and posted a **real** Rago usage event —
   Rago recorded `rithub_private_repo` for `railyard/billing-live2`
   (`GET /events` shows it; `lago_id` assigned).
3. `POST /subscriptions/sub_railyard/invoices` → **real invoice `INV-01097f1f`,
   total `1000` cents = $10.00** (2 private repos × $5 charge).
4. Bridge `/rago/invoice` → **real Mint transfer** `POST /v1/transfers`
   (org→treasury): balances moved org 99→**89** USD, platform 1→**11** USD,
   with a hash-linked **signed receipt** (`signer=mint-verifier-key-1`,
   ed25519 sig + attestation digest).

### Quota enforcement (`quota-guard/quota-guard.mjs`, `:8092`)
Pre-create gateway in front of `POST /orgs/:org/repos`. Reads the org's limit
from Rago (`GET /subscriptions/sub_<org>/entitlements` → `private_repos.max`),
counts existing private repos via the rithub API, and blocks over-limit.
Proven:
- **At limit** (3 repos, `max=3`): 4th private repo → **HTTP 402
  `private_repo_quota_exceeded`**; the repo was confirmed **not** created (404).
- Raised limit to 5 via a subscription entitlement override (`source=subscription`);
  next private repo → **HTTP 201 created**.

### Deeper rebrand (fully real — styled screenshots in `screenshots/`)
Config + full locale fork + templates + compiled theme, no Go fork:
- `[ui] DEFAULT_THEME=rithub` + `custom/public/assets/css/theme-rithub.css`
  (railyard-blue `#1f6feb` accent, imports the compiled `theme-forgejo-light.css`
  base) → served `data-theme="rithub"`; the browser resolves
  `--color-primary: #1f6feb`.
- `[ui.meta]` AUTHOR/DESCRIPTION/KEYWORDS → all meta tags read rithub/railyard.
- **Full locale fork:** the entire base `options/locale/locale_en-US.ini` (3180
  lines) is copied to `custom/options/locale/` and every visible `Forgejo`
  string (53 occurrences) rebranded to `rithub` — a *full* copy so cron
  task-name keys are present and boot is clean (a partial file crashed on missing
  keys). Lowercase `forgejo.org` URLs / `release.forgejo.org` DNS are preserved
  (functional).
- `custom/templates/base/footer_content.tmpl` → **"Powered by rithub · the
  railyard forge"**; forgejo.org links removed. Mail branding in
  `custom/templates/mail/common/footer_simple.tmpl`.
- **`make frontend` was run** (npm + webpack, compiled successfully) → the theme
  actually renders. `screenshots/rithub_login.png` and
  `screenshots/rithub_dashboard.png` show the styled, blue-accented rithub UI:
  navbar "R" logo + `rithub` wordmark, "Sign in with railyard-id" OIDC button,
  "Powered by rithub" footer.

## Honest status / owner-gated (whole rithub product)

**Live & proven on this machine (branch-only, no commits):**
- rithub = Forgejo 16.0.x backend built + booting on SQLite; real repos created
  via API + real `git clone`/`push`.
- Full billing chain: real forge webhook → HMAC-verified bridge → real Rago usage
  event → real $10 invoice `INV-01097f1f` → real Mint transfer w/ signed receipt
  (balances moved).
- Quota enforcement: over-limit private repo blocked (402, repo not created);
  under-limit allowed (201).
- SSO: `railyard-id` OIDC source registered; "Sign in with railyard-id" button
  renders on the styled login page.
- Rebrand: full locale fork + compiled theme; styled screenshots captured; no
  "Forgejo" text leakage on home/login/dashboard.

**Dev doubles (expected for local; swap for prod):**
- mint-devserver = in-memory ledger + auto-confirm funding ramp; ephemeral
  Postgres. Production runs `mint-server` (Postgres + a real payment provider)
  and Rago on managed Postgres.

**Owner-gated (needs real credentials/infra, not code):**
- A live railyard OIDC IdP `.well-known` endpoint + client secret to complete a
  real login round-trip (the source + button are wired).
- Production Rago/Mint API keys, webhook secrets, and the org→Mint-account map.

**Residual (cosmetic, documented):** 3 "Forgejo" mentions remain in one
hardcoded JS constant (`incorrect_root_url` in `web_src/js/features/
common-global.js`) — a warning shown only when the browser URL differs from
`ROOT_URL`, i.e. never on canonical access. Changing it is the one spot that
needs a Go/JS source edit + frontend rebuild; left as a documented next step.
