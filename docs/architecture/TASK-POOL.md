# Rithub / Ritgram architecture task pool

Source: adversarially-verified architecture scan `/tmp/arch-scan-RIT.json` (2026-11-28).
Scope: apps/ritgram (+ apps/gitea, apps/rit, apps/rithub, packages/rithub-cli).

## RIT-1 — dead duplicate modules in Ritgram backend (DONE, RIT-OPS)
Deleted 23 zero-caller files (OAuth/rate-limit/webhook duplicates + 17 more
dead services/middleware) plus 5 orphaned unit tests that imported them.
Kept the live implementations: `oauthService.ts`, `rateLimiter.ts`,
`webhookService.ts`, `forge/webhook/detect.ts`. tsc --noEmit: 0 errors
before and after. jest tests/unit: same 6 pre-existing failing suites
before/after (unrelated githubImportPreviewLimiter route-wiring issue, not
caused by this change); 30 failing / 768 passing before, 30 failing / 616
passing after (minus the 152 tests that lived only in the deleted files).

**Feature gap found, not silently dropped:** the deleted
`webhookDeliveryService.ts` had a more complete design than the live
`webhookService.ts` — `scheduleDelivery`, `attemptDelivery` (with retry
scheduling), `retryFailedDeliveries`, `getDeliveryHistory`, `testWebhook`.
The live outbound-webhook path (`webhookService.ts` +
`controllers/webhookController.ts`) today does one-shot delivery only: no
retry/backoff on failure, no delivery history exposed to users. Worth
porting retry+history into the live service as a real feature, not just
code to discard.

## RIT-2 — no single source of truth for the product domain/URL (DONE, RIT-OPS)
See commit below: added one site-URL module, collapsed `NEXT_PUBLIC_SITE_URL`
/ `NEXT_PUBLIC_GITEA_BASE_URL` / hardcoded literals into it, old env names
kept as fallbacks so live deploys don't break.

## RIT-3 — dormant Rust forge sitting live-looking in apps/ (DONE, RIT-OPS)
Moved `apps/rit` and `apps/rithub` (kept, not deleted, per owner's
never-delete rule) to `archive/rust-forge-not-deployed/`, fixed the
Cargo workspace members so the workspace still builds.

## RIT-4 — Rithub CLI published under a dead brand's npm scope (RIT-BRD)
Checked this machine for an npm token able to publish a Rithub-owned scope;
see the commit note for the result. No publish was performed.
