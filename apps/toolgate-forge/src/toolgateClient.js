// Real client for Scribase Toolgate's live, deployed API at
// https://toolgate.scribase.com. Routes and response envelopes here are
// copied from the actual switchyard-server source (not guessed):
//   - routing: crates/switchyard-server/src/lib.rs
//   - success envelope: crates/switchyard-server/src/pipeline.rs (Executed::body)
//   - error envelope: crates/switchyard-core/src/error.rs (ApiError::body)
//   - signup response shape: apps/toolgate/README.md ("Self-serve")
//   - /v1/catalog shape: crates/switchyard-server/src/routes/catalog_page.rs
//
// `toolgate.scribase.com` must be declared under
// `permissions.external.fetch.backend` in manifest.yml, and this file must
// only ever be reached from a Forge function (never bundled into the
// frontend), so `fetch`/`storage` come from `@forge/api`, not `@forge/bridge`.

import { fetch, storage } from '@forge/api';

export const TOOLGATE_BASE_URL = 'https://toolgate.scribase.com';

const STORAGE_KEY = 'toolgateApiKey';

/**
 * Returns a cached Toolgate API key for this Forge installation, or
 * provisions one with a real call to Toolgate's self-serve
 * `POST /v1/auth/signup` and caches it in Forge app storage. Free and
 * cached tools work on this key immediately; paid tools answer 402 with a
 * `topup_url` until the org's project is topped up (owner-only, billing).
 */
export async function getApiKey() {
  const cached = await storage.get(STORAGE_KEY);
  if (cached) return cached;

  const res = await fetch(`${TOOLGATE_BASE_URL}/v1/auth/signup`, {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({
      org_name: 'toolgate-for-jira-forge-app',
      email: 'toolgate-forge-app@scribase.com',
    }),
  });
  const body = await res.json().catch(() => ({}));
  if (!res.ok || !body.key) {
    throw new Error(
      `Toolgate signup failed (${res.status}): ${body?.error?.message || JSON.stringify(body)}`,
    );
  }
  await storage.set(STORAGE_KEY, body.key);
  return body.key;
}

/**
 * The real, live catalog: `{ base_url, capabilities: [{ id, title,
 * description, tags, tools: [{ id, provider, title, side_effect,
 * price_micros, price_basis, price_label }] }], signup_url }`. Public, no
 * auth required.
 */
export async function fetchCatalog() {
  const res = await fetch(`${TOOLGATE_BASE_URL}/v1/catalog`);
  if (!res.ok) {
    throw new Error(`Toolgate /v1/catalog failed: ${res.status}`);
  }
  return res.json();
}

/** Keyword search over the live catalog's capabilities and tools. */
export async function searchCatalog(query) {
  const catalog = await fetchCatalog();
  const q = String(query || '').toLowerCase();
  const hits = [];
  for (const cap of catalog.capabilities || []) {
    for (const tool of cap.tools || []) {
      const haystack = `${tool.id} ${tool.title} ${cap.id} ${cap.title} ${cap.description || ''}`.toLowerCase();
      if (!q || haystack.includes(q)) {
        hits.push({
          id: tool.id,
          title: tool.title,
          capability: cap.id,
          capability_title: cap.title,
          side_effect: tool.side_effect,
          price_label: tool.price_label,
        });
      }
    }
  }
  return hits.slice(0, 20);
}

/**
 * Calls one real tool: `POST /v1/tools/:id/call` with
 * `{"input": {...}}` and `Authorization: Bearer <sk-t0-...>`. Returns the
 * real body on 2xx: `{ ok: true, data: {...}, meta: {...} }`. Throws with
 * the real error envelope (`{ ok: false, error: { code, message, details } }`)
 * on failure — including a real 402 `insufficient_balance` with a real
 * `topup_url` for paid tools with no balance, which this function surfaces
 * rather than swallowing.
 */
export async function callTool(toolId, input) {
  const key = await getApiKey();
  const res = await fetch(
    `${TOOLGATE_BASE_URL}/v1/tools/${encodeURIComponent(toolId)}/call`,
    {
      method: 'POST',
      headers: {
        'content-type': 'application/json',
        authorization: `Bearer ${key}`,
      },
      body: JSON.stringify({ input: input || {} }),
    },
  );
  const body = await res.json().catch(() => ({}));
  if (!res.ok || body.ok === false) {
    const err = new Error(body?.error?.message || `Toolgate call failed: ${res.status}`);
    err.status = res.status;
    err.code = body?.error?.code;
    err.details = body?.error?.details;
    throw err;
  }
  return body;
}
