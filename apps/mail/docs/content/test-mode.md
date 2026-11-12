---
title: Test mode
nav: Test mode
description: How to test Scribase Mail without sending real email. Test API keys (sm_test_), sandbox recipient addresses that simulate delivery, bounce and complaint, and what works today.
---

Test mode lets you run your whole integration (send, webhooks, suppression) without any message leaving our system. It is being finished alongside the SMTP listener. {soon}

## What test mode will do

- **Test API keys** start with `sm_test_`. Every request with a test key is accepted, validated and logged exactly like production, and webhooks fire, but nothing is handed to a mail server.
- **Sandbox recipients** simulate outcomes so you can exercise every webhook branch:

| Recipient | Result within 5 seconds |
|---|---|
| `delivered@sandbox.scribase.com` | `email.sent` then `email.delivered` |
| `bounced@sandbox.scribase.com` | `email.bounced`, address added to the suppression list |
| `complained@sandbox.scribase.com` | `email.complained`, address added to the suppression list |
| `delayed@sandbox.scribase.com` | `email.delivery_delayed`, then `email.delivered` |

- Test sends appear in `GET /emails` with `last_event` set as above, so your dashboard and reconciliation code see realistic data.
- Test mode traffic does not count toward your monthly quota.

## How to test today

Until test keys ship, use a real `sending_access` key restricted to a verified domain and send to your own inbox. Everything else below already works:

- **Validation without sending**: `POST /emails` with a `from` on an unverified domain returns `403 validation_error` after the full body validation has run, so malformed payloads fail with the real `422` messages first.
- **Idempotency**: reuse an `Idempotency-Key` to check that your retry logic receives the same `id`.
- **Webhooks**: create an endpoint with `POST /webhooks`, send one email, verify the signature with [`webhooks.verify`](../webhooks/). Reporting `POST /emails/{id}/events` with `{ "type": "bounced" }` from a full-access key triggers `email.bounced` and the suppression, so you can rehearse the bounce path on a real message to yourself.
- **Auth flows**: the auth endpoints always answer `200` to well-formed requests, so you can drive sign-up pages against a real project with your own address.

## Local development

The server is open source (MIT) and runs with Postgres and any SMTP sink. The `mail-auth` dev server writes every message to `/tmp/mail-auth-outbox/*.eml` instead of sending, which is how the [TypeScript SDK](../sdk-typescript/) example drives the magic-link and OTP flows end to end on a laptop.
