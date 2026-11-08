# Context Passport TypeScript SDK

Dependency-free client for the Context Passport (Identity Lock) API for Node
20+ and modern browsers — `passport-sdk-ts` from `ARCHITECTURE.md`'s crate
table, first-class because Menivor (the first heavy consumer) is TypeScript.

Lock an identity once — a character, a brand, a persona, a voice, a style —
and reproduce it consistently on any provider:

```ts
import { PassportClient } from "@railyard/context-passport-sdk";

const passport = new PassportClient({
  baseUrl: "https://context-passport.ereboslab.com",
  apiKey: process.env.PASSPORT_API_KEY!, // operator key, or a PASSPORT_OWNER_KEYS tenant key
});

const brand = await passport.create({
  idempotency_key: "menivor:brand:acme-reel-1",
  kind: "brand",
  owner: "menivor",
  assets: {
    kind: "brand",
    palette: ["#0b0b0f", "#e6e6e6"],
    voice_tone: "confident, concise, no corporate filler",
  },
});

await passport.lock(brand.id);

const generation = await passport.generate(brand.id, {
  provider: "groq",
  modality: "text",
  prompt: "Write a launch tweet for the new drop in this brand's voice.",
});

console.log(generation.output_text);
```

Every create/patch/lock/version/resolve/generate/attest/artifact route in
`ARCHITECTURE.md`'s API surface table is exposed with its real request/response
shape, including the five typed asset kinds (character/brand/persona/voice/style)
and their partial-edit patches. Non-2xx responses raise a typed
`PassportApiError` carrying the server's stable error `code` (`version_locked`,
`needs_artifact`, `resolve_unavailable`, ...).

Never ship the Passport API key to a browser or mobile binary — keep
`PassportClient` behind your own backend, the same rule as every other
Railyard rail client (Mint, Vend).

## Status

v0.1.0 — the Sx0 surface area (create, draft edit, lock, version, resolve,
generate, attest, provenance, artifacts). `passport-consistency` (the
consistency moat, Sx3) has no SDK surface yet because the server doesn't
expose it yet; this client will grow alongside the server, not ahead of it.
