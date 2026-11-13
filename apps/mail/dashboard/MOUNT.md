# Scribase Mail dashboard: mounting and API needs

Static files only: `index.html`, `styles.css`, `config.js`, `js/**`. No build step,
no CDN, no framework. Hash routing (`#/emails`, `#/domains/{id}` ...), so one
`index.html` serves every screen.

## Mount (one line in `crates/mail-server`)

`tower-http` needs the `fs` feature (`features = ["trace", "fs"]`), then in
`main.rs` after `build_app`:

```rust
let app = app.nest_service("/dashboard", tower_http::services::ServeDir::new(env_or("DASHBOARD_DIR", "apps/mail/dashboard")));
```

That is it. The dashboard calls the API on the same origin (`config.js` ships
with `apiBase: ""`), so no CORS and no cookie endpoint are needed: the session is
the mail-auth JWT, kept in `localStorage`, sent as `Authorization: Bearer` plus
`X-Account-Id`. `index.html` fixes a missing trailing slash itself
(`/dashboard` -> `/dashboard/`), so no redirect route is required.

Exclude `mock/` from the deployed directory (or leave it; it is never served by
ServeDir as anything but a text file).

## One-time setup (ops / owner)

1. A mail-auth project with slug `dashboard` (or set `window.MAIL_DASHBOARD.project`
   in `config.js`), `jwt_audience` = `DASHBOARD_JWT_AUDIENCE` (`scribase-mail`),
   `from_address` on the system domain, and `allowed_redirect_origins` containing
   the dashboard origin, e.g. `https://mail.scribase.com`. The dashboard sends
   `redirect_to = <origin>/dashboard/`.
2. `SYSTEM_FROM_ADDRESS` set, otherwise invitations are created but not emailed
   (the Team screen says so).
3. Consider `AUTH_JWT_TTL_SECS` longer than the default 3600 for this project:
   the dashboard signs the user out when the JWT expires (no refresh endpoint).

## Local dev against a separate API origin

Edit `config.js` -> `apiBase: "http://127.0.0.1:8790"`. The API then needs a
CORS layer (`tower_http::cors::CorsLayer` allowing the dashboard origin, headers
`authorization, content-type, x-account-id`, methods GET/POST/PATCH/DELETE).
Not needed in production (same origin).

Mock for UI work without Postgres: `python3 mock/mock_server.py` (port 8795,
`MOCK_BILLING=on` to exercise the billing panel). Magic links are not emailed;
`GET /__mock/last-link` returns the verify URL.

## What the dashboard calls

| Screen | Endpoints |
|---|---|
| Login | `POST /auth/magic-link` {email, redirect_to, project}; consumes `#access_token=...` from `GET /auth/verify` |
| Account picker / onboarding | `GET /accounts`, `POST /accounts`, `GET /accounts/{id}` |
| Onboarding | `POST /domains`, `GET /domains/{id}`, `POST /domains/{id}/verify`, `POST /api-keys`, `POST /emails` |
| Emails | `GET /emails?limit&after`, `GET /emails/{id}`, `POST /emails/{id}/cancel` |
| Domains | `GET/POST /domains`, `GET/PATCH/DELETE /domains/{id}`, `POST /domains/{id}/verify` (uses `records[]`: record, name, type, value, ttl, status, priority, purpose) |
| API keys | `GET/POST /api-keys` (`mode: live|test`), `DELETE /api-keys/{id}` |
| Webhooks | `GET/POST /webhooks`, `GET/PATCH/DELETE /webhooks/{id}` (`signing_secret` on get) |
| Suppressions | `GET /suppressions?limit=1000`, `POST /suppressions`, `DELETE /suppressions/{address}` |
| Team | `GET/POST /accounts/{id}/members`, `PATCH/DELETE /accounts/{id}/members/{user_id}`, `DELETE /accounts/{id}/invites/{invite_id}` |
| Usage and plan | `GET /usage`, `GET /audit-log?limit=50`, `GET /billing`, `POST /billing/checkout` |

Errors are read in Resend shape `{statusCode, name, message}`; 401 on a session
call signs the user out.

## API pieces that are missing (the UI degrades gracefully today)

1. **`GET /billing`** and **`POST /billing/checkout`** (being built). The panel
   reads, all optional: `plan` (string or `{name}`), `description`, `limits`
   (`emails_per_day`, `emails_per_month`), `status`, `renews_at` /
   `current_period_end`, `next_plan`, `upgrade_label`, `portal_url`. Checkout
   body sent: `{plan, success_url, cancel_url}`; expected reply `{url}` (also
   accepts `checkout_url`). On 404 the panel falls back to `GET /usage` limits
   and the Upgrade button explains upgrades are not available yet.
2. **`GET /emails/{id}/events`**: status history with timestamps
   (`{data:[{type, message, created_at}]}`). Today only `last_event` exists, so
   the timeline shows the latest state and says per-event times are not exposed.
   (`POST /emails/{id}/events` exists for feedback; GET answers 405.)
3. **`GET /emails/{id}/webhook-deliveries`** and **`GET /webhooks/{id}/deliveries`**:
   `{data:[{type, endpoint, email_id, status, response_status, attempts, created_at}]}`.
   The delivery tables render when these appear; until then a note is shown.
4. **`GET /emails?test=true|false`** server-side filter. The live/test switch
   filters the current page client-side, so a page can look short in test mode.
5. **`GET /suppressions?q=`** search. Client-side today over the first 1000 rows.
6. **Magic-link failure for browsers**: `GET /auth/verify` with a bad or used
   token returns JSON 400 to the browser tab. Nicer: when the token row has a
   `redirect_to` origin recorded or `Accept` is `text/html`, redirect to
   `<redirect_to>#error=invalid_token` so the dashboard can show "link expired,
   request a new one" (it reads `#error=` and shows the login form; adding that
   is a two-line change in `js/session.js` once the server does it).
7. Optional: `POST /auth/refresh` (or a longer `jwt_ttl`) so an open tab does
   not get signed out after an hour.

## Files

```
dashboard/
  index.html          shell + trailing-slash fix
  config.js           apiBase, project slug, docs link (plain script, swap per deploy)
  styles.css          one file, black/white, system fonts
  js/app.js           bootstrap, sidebar, account picker, live/test switch, hash router
  js/api.js           fetch wrapper + every endpoint the UI uses
  js/session.js       JWT storage, login fragment consumption, account + mode persistence
  js/router.js, js/ui.js, js/snippets.js
  js/views/*.js       login, start (onboarding), emails, domains, keys, webhooks, suppressions, team, usage
  mock/mock_server.py stdlib mock of the documented endpoints (dev only)
```
