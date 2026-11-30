# rithub-billing

Checkout + webhook for the one self-serve paid plan on Rithub ("Rithub
Pro"), RIT-MON lane, 2026-11-30. Zero npm dependencies, same style as
`rithub-mcp` next to it.

## Routes (served behind Caddy at `https://rithub.dev/billing/*`)

- `GET /billing/checkout?plan=pro|pro-year` -- creates a live Dodo Payments
  checkout session for the allowlisted plan and 302-redirects the browser
  straight to `checkout_url`. No form, one click from the pricing page.
- `POST /billing/webhook` -- verifies the Standard-Webhooks signature with
  the real Dodo signing secret, then records the entitlement.
- `GET /billing/success` -- plain thank-you page, Dodo's `return_url`.
- `GET /billing/admin?token=...` -- owner-only JSON view of who currently
  has an active/revoked/on_hold Pro entitlement. Token in
  `/etc/products/rithub-billing.env` (`RITHUB_BILLING_ADMIN_TOKEN`).
- `GET /billing/health` -- `{ ok: true, configured: bool }`, no secrets.

## Who paid -> account, mails, Pro list (2026-11-30)

This service only records who paid (`data/entitlements.json`). The
`rithub-lifecycle` timer (every 15 min, `apps/rithub-lifecycle/rithub_pro.py`)
reads that file and:
- links each payment to the Rithub login with the same email;
- mails the customer once when Pro turns on, and mails the owner on every
  status change (active / revoked / on_hold);
- writes `/var/lib/rithub-lifecycle/pro-users.json` (`{login: status}`).

Free has no repo/storage limits today, so there is no quota to raise.
Later Pro-only limits or badges read `pro-users.json`, not Dodo directly.

Source of truth for this code is this repo dir; the running copy is
`/home/deploy/apps/rithub-billing` on railyard-box (pm2 `rithub-billing`).

## Env (`/etc/products/rithub-billing.env`, never committed)

```
DODO_API_KEY=            # shared live Dodo key (same business as the
                          # railyard-console billing note in plans/railyard.md)
DODO_WEBHOOK_SECRET=     # secret for webhook endpoint ep_3MpCw0JeRqWxuKpTiWbm4sxZ2R6
DODO_PRODUCT_ID_PRO_MONTH=   # pdt_0Nt4BZupcvdjUkspreaGW -- Rithub Pro, $9/mo
DODO_PRODUCT_ID_PRO_YEAR=    # pdt_0Nt4BbVQtlx065dnL55Qd -- Rithub Pro yearly, $90/yr
RITHUB_BILLING_ADMIN_TOKEN=
```
