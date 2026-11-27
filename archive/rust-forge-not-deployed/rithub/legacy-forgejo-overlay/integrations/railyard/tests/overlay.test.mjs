// Unit tests for the rithub->railyard billing overlay.
// Run: node --test  (from integrations/railyard/tests, or `node --test tests`)
//
// Covers the three HIGH fixes:
//   1. deterministic transaction_id (idempotency / no double-billing)
//   2. settlement auth: Rago-signature verify, fail-closed when secret unset
//   3. quota guard covering org/user/web create + visibility change
import { test, before } from 'node:test';
import assert from 'node:assert/strict';
import crypto from 'node:crypto';

let bridge;
let guard;

before(async () => {
  // Mint settlement config must exist BEFORE bridge import (module consts).
  process.env.MINT_BASE_URL = 'http://mint.test';
  process.env.MINT_API_KEY = 'mint_key';
  // Multi-tenant org -> Mint account map (each org settles from its OWN acct).
  process.env.MINT_ORG_ACCT_MAP = JSON.stringify({ acme: 'acct_acme', railyard: 'acct_railyard' });
  process.env.MINT_PLATFORM_ACCT = 'acct_platform';
  delete process.env.MINT_ORG_ACCT;
  delete process.env.MINT_ORG_ID;
  delete process.env.DRY_RUN; // exercise the real fetch path (mocked per-test)
  bridge = await import('../webhook-bridge/bridge.mjs');
  guard = await import('../quota-guard/quota-guard.mjs');
});

const forgeSig = (body, secret) => crypto.createHmac('sha256', secret).update(body).digest('hex');
const ragoSig = (body, secret) => crypto.createHmac('sha256', secret).update(body).digest('base64');

// ---------------------------------------------------------------------------
// Fix 2 — settlement auth (verifyRago fail-closed) + forge verify
// ---------------------------------------------------------------------------

test('verifyRago fails closed when settlement secret is unset', () => {
  assert.equal(bridge.verifyRago('{"invoice":1}', 'any-sig', ''), false);
  assert.equal(bridge.verifyRago('{"invoice":1}', ragoSig('{"invoice":1}', 'x'), ''), false);
});

test('verifyRago accepts a valid Rago (Lago) base64 HMAC signature', () => {
  const secret = 'rago-hmac-key';
  const body = '{"webhook_type":"invoice.created","invoice":{"total_amount_cents":500}}';
  assert.equal(bridge.verifyRago(body, ragoSig(body, secret), secret), true);
});

test('verifyRago rejects a wrong or absent signature', () => {
  const secret = 'rago-hmac-key';
  const body = '{"invoice":{}}';
  assert.equal(bridge.verifyRago(body, ragoSig(body, 'other-key'), secret), false); // wrong key
  assert.equal(bridge.verifyRago(body, 'sha256=deadbeef', secret), false); // wrong scheme/value
  assert.equal(bridge.verifyRago(body, undefined, secret), false); // absent
});

test('forge verify: dev accept-all only when secret unset, else hex HMAC gate', () => {
  const secret = 'forge-secret';
  const body = '{"action":"created"}';
  assert.equal(bridge.verify(body, undefined, ''), true); // dev accept-all (usage-only route)
  assert.equal(bridge.verify(body, forgeSig(body, secret), secret), true); // valid
  assert.equal(bridge.verify(body, 'bad', secret), false); // invalid
  assert.equal(bridge.verify(body, undefined, secret), false); // absent w/ secret set
});

// ---------------------------------------------------------------------------
// Fix 1 — deterministic transaction_id (idempotency)
// ---------------------------------------------------------------------------

const privRepoPayload = {
  action: 'created',
  repository: { id: 42, private: true, full_name: 'acme/secret', owner: { username: 'acme' } },
};

test('toRagoEvents: same delivery id => same transaction_id (Rago dedupes redelivery)', () => {
  const a = bridge.toRagoEvents('repository', privRepoPayload, 'DELIV-ABC');
  const b = bridge.toRagoEvents('repository', privRepoPayload, 'DELIV-ABC');
  assert.equal(a.length, 1);
  assert.equal(a[0].code, 'rithub_private_repo');
  assert.equal(a[0].transaction_id, b[0].transaction_id);
  assert.equal(a[0].external_customer_id, 'acme');
});

test('toRagoEvents: different delivery id => different transaction_id', () => {
  const a = bridge.toRagoEvents('repository', privRepoPayload, 'DELIV-ABC');
  const c = bridge.toRagoEvents('repository', privRepoPayload, 'DELIV-XYZ');
  assert.notEqual(a[0].transaction_id, c[0].transaction_id);
});

test('toRagoEvents: no delivery id falls back to a STABLE hash (never random)', () => {
  const d = bridge.toRagoEvents('repository', privRepoPayload, '');
  const e = bridge.toRagoEvents('repository', privRepoPayload, '');
  assert.equal(d[0].transaction_id, e[0].transaction_id);
  assert.ok(d[0].transaction_id.startsWith('rithub_'));
});

// ---------------------------------------------------------------------------
// Settlement amount math (cents -> micro-USD) + deterministic idem key
// ---------------------------------------------------------------------------

test('settleInvoiceViaMint: 1 cent = 10_000 micros, deterministic idem_key, per-org from-account', async () => {
  const orig = globalThis.fetch;
  let captured;
  globalThis.fetch = async (url, opts) => {
    captured = { url, headers: opts.headers, body: JSON.parse(opts.body) };
    return { ok: true, status: 200, text: async () => 'ok' };
  };
  try {
    const r = await bridge.settleInvoiceViaMint({ external_customer_id: 'acme', total_amount_cents: 1234, number: 'INV-9', lago_id: 'lago-abc' });
    assert.ok(r.ok);
    assert.equal(captured.url, 'http://mint.test/v1/transfers');
    assert.equal(captured.body.amount_micros, 12_340_000); // 1234 cents * 10_000
    assert.equal(captured.body.from, 'acct_acme'); // resolved from external_customer_id
    assert.equal(captured.body.to, 'acct_platform');
    assert.equal(captured.body.idem_key, 'rithub-invoice-lago-abc'); // stable across retries
    assert.equal(captured.headers['X-API-Key'], 'mint_key');
  } finally {
    globalThis.fetch = orig;
  }
});

// ---------------------------------------------------------------------------
// Money fix A — multi-tenant: each org settles from its OWN account; an
// unmapped org fails closed (never drains a shared/default account).
// ---------------------------------------------------------------------------

test('resolveOrgAccount maps each org to its own Mint account', () => {
  assert.equal(bridge.resolveOrgAccount('acme'), 'acct_acme');
  assert.equal(bridge.resolveOrgAccount('railyard'), 'acct_railyard');
});

test('resolveOrgAccount fails closed for an unmapped org and for empty id', () => {
  assert.equal(bridge.resolveOrgAccount('unknown_org'), undefined);
  assert.equal(bridge.resolveOrgAccount(''), undefined);
  assert.equal(bridge.resolveOrgAccount(undefined), undefined);
});

test('resolveOrgAccount honors legacy MINT_ORG_ACCT only for its own MINT_ORG_ID', () => {
  const env = { MINT_ORG_ACCT: 'acct_solo', MINT_ORG_ID: 'solo' };
  assert.equal(bridge.resolveOrgAccount('solo', env), 'acct_solo');
  assert.equal(bridge.resolveOrgAccount('other', env), undefined); // never a catch-all
});

test('settleInvoiceViaMint REFUSES an unmapped org (no wrong-account drain)', async () => {
  const orig = globalThis.fetch;
  let called = false;
  globalThis.fetch = async () => { called = true; return { ok: true, status: 200, text: async () => 'ok' }; };
  try {
    const r = await bridge.settleInvoiceViaMint({ external_customer_id: 'ghost', total_amount_cents: 999, lago_id: 'lago-x' });
    assert.equal(r.ok, false);
    assert.equal(called, false); // no transfer attempted for an unmapped org
    assert.match(r.text, /no Mint account mapping/);
  } finally {
    globalThis.fetch = orig;
  }
});

test('settleInvoiceViaMint refuses a non-positive amount (defense in depth)', async () => {
  const orig = globalThis.fetch;
  let called = false;
  globalThis.fetch = async () => { called = true; return { ok: true, status: 200, text: async () => 'ok' }; };
  try {
    const zero = await bridge.settleInvoiceViaMint({ external_customer_id: 'acme', total_amount_cents: 0, lago_id: 'z' });
    assert.equal(zero.ok, false);
    const neg = await bridge.settleInvoiceViaMint({ external_customer_id: 'acme', total_amount_cents: -5, lago_id: 'n' });
    assert.equal(neg.ok, false);
    assert.equal(called, false);
  } finally {
    globalThis.fetch = orig;
  }
});

// ---------------------------------------------------------------------------
// Money fix B — only FINALIZED, positive-total invoices settle. Drafts,
// voided, payment_failure and zero-total deliveries never move funds.
// ---------------------------------------------------------------------------

test('isSettleableInvoice accepts only finalized, positive-total invoices', () => {
  assert.equal(bridge.isSettleableInvoice('invoice.created', { total_amount_cents: 500 }), true);
  assert.equal(bridge.isSettleableInvoice('invoice.generated', { total: 100 }), true);
  // non-billable lifecycle events
  assert.equal(bridge.isSettleableInvoice('invoice.drafted', { total_amount_cents: 500 }), false);
  assert.equal(bridge.isSettleableInvoice('invoice.payment_failure', { total_amount_cents: 500 }), false);
  assert.equal(bridge.isSettleableInvoice('invoice.voided', { total_amount_cents: 500 }), false);
  assert.equal(bridge.isSettleableInvoice(undefined, { total_amount_cents: 500 }), false);
  // draft/voided status or zero total, even under a settleable type
  assert.equal(bridge.isSettleableInvoice('invoice.created', { status: 'draft', total_amount_cents: 500 }), false);
  assert.equal(bridge.isSettleableInvoice('invoice.created', { status: 'voided', total_amount_cents: 500 }), false);
  assert.equal(bridge.isSettleableInvoice('invoice.created', { total_amount_cents: 0 }), false);
  assert.equal(bridge.isSettleableInvoice('invoice.created', { total_amount_cents: -10 }), false);
});

// ---------------------------------------------------------------------------
// Fix 3 — quota guard route coverage + threshold enforcement
// ---------------------------------------------------------------------------

test('truthy parses web-form / query private flags', () => {
  for (const v of ['on', 'true', '1', 'yes', true]) assert.equal(guard.truthy(v), true);
  for (const v of [undefined, null, 'false', '0', 'off', '']) assert.equal(guard.truthy(v), false);
});

test('classify intercepts every previously-bypassable surface', () => {
  assert.equal(guard.classify('POST', '/api/v1/orgs/acme/repos').kind, 'org_create');
  assert.equal(guard.classify('POST', '/orgs/acme/repos').kind, 'org_create');
  assert.equal(guard.classify('POST', '/api/v1/user/repos').kind, 'user_create'); // was a bypass
  assert.equal(guard.classify('POST', '/repo/create').kind, 'web_create'); // was a bypass
  assert.equal(guard.classify('PATCH', '/api/v1/repos/acme/widget').kind, 'visibility'); // was a bypass
  // non-covered requests pass through untouched
  assert.equal(guard.classify('GET', '/api/v1/orgs/acme/repos'), null);
  assert.equal(guard.classify('POST', '/api/v1/repos/acme/widget/issues'), null);
});

const stubDeps = (limit, current) => ({
  getLimit: async () => ({ ok: true, limit }),
  countPrivate: async () => current,
});

test('evaluateQuota BLOCKS each covered private path at the limit', async () => {
  // Each covered surface funnels a "will be private" intent into evaluateQuota.
  const covered = [
    { req: ['POST', '/api/v1/orgs/acme/repos'], owner: 'acme' },
    { req: ['POST', '/api/v1/user/repos'], owner: 'alice' },
    { req: ['POST', '/repo/create'], owner: 'alice' },
    { req: ['PATCH', '/api/v1/repos/acme/widget'], owner: 'acme' },
  ];
  for (const { req, owner } of covered) {
    assert.ok(guard.classify(...req), `route ${req[1]} must be intercepted`);
    const d = await guard.evaluateQuota({ owner, willBePrivate: true }, stubDeps(3, 3));
    assert.equal(d.action, 'block', `${req[1]} should block at limit`);
    assert.equal(d.limit, 3);
    assert.equal(d.current, 3);
  }
});

test('evaluateQuota FORWARDS each covered private path under the limit', async () => {
  for (const owner of ['acme', 'alice']) {
    const d = await guard.evaluateQuota({ owner, willBePrivate: true }, stubDeps(3, 2));
    assert.equal(d.action, 'forward');
  }
});

test('evaluateQuota forwards public/no-op changes WITHOUT counting', async () => {
  let counted = false;
  const deps = {
    getLimit: async () => ({ ok: true, limit: 0 }),
    countPrivate: async () => { counted = true; return 0; },
  };
  const d = await guard.evaluateQuota({ owner: 'acme', willBePrivate: false }, deps);
  assert.equal(d.action, 'forward');
  assert.equal(counted, false); // public path never consults the limit/count
});

test('evaluateQuota: unmetered (no entitlement) forwards; billing outage => billing_unavailable', async () => {
  const unmetered = await guard.evaluateQuota({ owner: 'acme', willBePrivate: true }, stubDeps(Infinity, 999));
  assert.equal(unmetered.action, 'forward');

  const outage = await guard.evaluateQuota(
    { owner: 'acme', willBePrivate: true },
    { getLimit: async () => ({ ok: false, reason: 'rago 500' }), countPrivate: async () => 0 },
  );
  assert.equal(outage.action, 'billing_unavailable');
  assert.equal(outage.reason, 'rago 500');
});
