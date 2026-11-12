---
title: Test mode
nav: Test mode
description: How to test Scribase Mail without sending real email. Test API keys (sk_test_), sandbox recipient addresses that simulate delivery, bounce, delay and complaint, and what is metered.
---

Test mode lets you run your whole integration (send, webhooks, suppression handling) without any message leaving our system.

## Test API keys

Test keys start with `sk_test_`. Create one with `POST /api-keys` and `{ "name": "ci", "mode": "test" }` (or `mail-server create-key --test` on your own install). Every request made with a test key is accepted, validated and logged exactly like production, and your webhooks fire, but nothing is handed to a mail server:

- No domain is required: send from any address on `test.scribase.dev`.
- Sends are stored with `"test": true` (visible in `GET /emails` and `GET /emails/{id}`) and go through a simulated transport.
- Test traffic is not metered against your limits; it only bumps the `emails_test` counter in `GET /usage`.
- Test sends never touch the suppression lists, so a simulated bounce cannot block a real customer later.
- Webhook payloads carry `"test": true` at the top level and inside `data`.
- Test keys work on the SMTP submission port too (username `scribase`, password the `sk_test_` key).

## Sandbox recipients

Recipients on `test.scribase.dev` (alias: `sandbox.scribase.com`) script the outcome so you can exercise every webhook branch:

| Recipient | Result within 5 seconds |
|---|---|
| `delivered@test.scribase.dev` | `email.sent` then `email.delivered` |
| `bounced@test.scribase.dev` | `email.bounced` (550 5.1.1); `last_event` becomes `bounced` |
| `soft-bounce@test.scribase.dev` (alias `delayed@`) | `email.delivery_delayed` (451), then `email.delivered` after the retry |
| `complained@test.scribase.dev` | `email.delivered`, then `email.complained` |
| `suppressed@test.scribase.dev` | `email.suppressed`; nothing is sent |

Any other recipient with a test key behaves like `delivered@`.

## Rehearsing the bounce path on a real message

With a live full-access key you can also report `POST /emails/{id}/events` with `{ "type": "bounced" }` (or `complained`, `delivered`, `delayed`) on a message you sent to yourself. That triggers the same `email.bounced` webhook and suppression as a real DSN, which is how the inbound bounce pipeline reports asynchronous bounces internally.

## Local development

The server is open source (MIT) and runs with Postgres and any SMTP sink. The `mail-auth` dev server writes every message to `/tmp/mail-auth-outbox/*.eml` instead of sending, which is how the [TypeScript SDK](../sdk-typescript/) example drives the magic-link and OTP flows end to end on a laptop.
