# mail-core

Scribase Mail domain logic: multi-tenant accounts, the Postgres-backed send
queue, DKIM signing, DNS record generation and verification, the SMTP relay
transport, test-mode simulation, suppression lists, usage metering, audit log,
event log and signed webhooks.

Independent implementation, written without reference to useSend source.

Wire shapes follow Resend's public API docs; mail formats follow RFC 5321/5322,
RFC 6376 (DKIM, `rsa-sha256`, `relaxed/relaxed`) and RFC 8058 (one-click
unsubscribe). Licence: MIT.

## Tenancy

Every row belongs to an account (`mail_accounts`). `mail_account_members`
maps a mail-auth user (`sub` of the session JWT) to an account with a role:
`owner > admin > developer > viewer`. Invitations live in
`mail_account_invites`. The built-in account `00000000-0000-0000-0000-000000000001`
(`SYSTEM_ACCOUNT_ID`) owns pre-multi-tenant rows after the backfill migration,
internal senders (`CoreSender::new`) and keys minted by the `create-key` CLI.

A domain name may be registered by several accounts while pending, but only
one account can hold it `verified` (partial unique index). Suppressions are
per account; hard bounces and complaints are also written to
`mail_global_suppressions`, which applies to everyone.

## Test mode

`sk_test_` keys never deliver. Their emails are stored with `test = true`,
need no registered domain (use `test.scribase.dev` as the from-domain), go
through `SimulatedTransport`, are not metered against limits (they bump
`emails_test` only) and never touch the suppression lists. Magic recipients on
`test.scribase.dev` (or `sandbox.scribase.com`): `delivered@`, `bounced@`
(550 5.1.1), `soft-bounce@` / `delayed@` (451, then delivered 5 s later),
`complained@` (delivered, then a complaint), `suppressed@`. Webhook payloads
carry `"test": true` at the top level and in `data`.

## Modules

| Module | What it does |
|---|---|
| `account` | `Account`, `Role`, `AccountMember`, `AccountInvite`, `Actor`, `AuditEntry`, `UsageDay`, `SYSTEM_ACCOUNT_ID`. |
| `auth` | `authenticate_api_key(&PgStore, raw) -> Result<Option<KeyContext>>`: shared key resolution for the HTTP API, SMTP submission and hook adapters. |
| `request` | The Resend-compatible `SendRequest` body and `validate()` (everything checkable without the database). |
| `enqueue` | `Caller { account_id, api_key_id, restricted_domain, test }`, `enqueue()` (account active + under caps, domain, suppression, insert, usage bump) and `CoreSender` (`mail_types::EmailSender`). |
| `raw` | `enqueue_raw(store, cfg, caller, raw_rfc5322, envelope_rcpts)`: queue a finished message verbatim, keeping the client's `Message-ID` and header-only `To`/`Cc`. |
| `worker` | `Worker::new(store, cfg, secret, transport)`; `run()` claims due rows (`FOR UPDATE SKIP LOCKED`), renders (or takes `raw_message`), DKIM-signs, delivers through `Arc<dyn Transport>` or the simulator, maps results to status / retry / suppression. |
| `simulate` | `SimulatedTransport` and the magic-recipient scripts. |
| `transport` | `RelayTransport`: lettre STARTTLS smarthost (`SMTP_*`). `SMTP_TLS=off` is for a local dev sink only. |
| `dkim`, `dns`, `mime`, `verp`, `tokens`, `tracking` | Signing, DNS records + real verification, MIME assembly, VERP return paths, signed unsubscribe/tracking tokens. |
| `events` | Event log + per-account webhook fan-out. `record_inbound_event(pool, email_id, kind, detail)` lets the inbound server report async bounces/complaints/deliveries. |
| `webhooks` | Svix-style signing and the retrying delivery worker. Event types include `email.suppressed`. |
| `store` | `PgStore`: all SQL, account-scoped. `migrate()` ignores sibling crates' migrations in `_sqlx_migrations`. Tables use the `mail_` prefix; migrations in `migrations/`. |

## Statuses

`queued → scheduled → sent → delivered | delivery_delayed | bounced | complained | failed | canceled | suppressed | opened | clicked`
(the Resend `last_event` vocabulary plus `suppressed`). A relay 250 means
`sent`; the direct MTA and the simulator report `delivered`.

## Metering

`mail_usage` holds per-account daily counters (`emails_sent`, `emails_test`,
`recipients`), bumped when an email is accepted onto the queue. Account
`limits` JSON (`emails_per_day`, `emails_per_month`) is enforced for real
sends only; a `paused` or `suspended` account refuses every send.
