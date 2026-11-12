#!/usr/bin/env node
// rithub private-repo quota guard (the *blocking* half of billing).
//
// Forgejo/rithub has no built-in "max private repos per plan" check. This guard
// is the Forgejo-native enforcement point that needs no Go fork: a thin
// pre-create/pre-visibility-change gateway placed (via a reverse proxy) in front
// of EVERY surface that can produce or reveal a private repository. Before a
// repo becomes private it:
//   1. reads the owner's resolved entitlement from Rago
//      (GET /subscriptions/sub_<owner>/entitlements -> feature `private_repos`,
//       privilege `max`), i.e. the plan's limit;
//   2. counts the owner's existing private repos via the rithub API;
//   3. blocks with 402 if the change would exceed the limit, else forwards the
//      request to rithub and returns its response verbatim.
//
// Surfaces covered (each was previously a bypass):
//   POST  /api/v1/orgs/:org/repos     org private-repo create
//   POST  /api/v1/user/repos          personal private-repo create
//   POST  /repo/create                web-UI create (urlencoded, uid+private)
//   PATCH /api/v1/repos/:owner/:repo  public -> private visibility change
//
// Dependency-free (Node stdlib). Env:
//   PORT              default 8092
//   FORGE_BASE_URL    e.g. http://localhost:3210
//   FORGE_TOKEN       rithub admin/org token (repo:create + org:read)
//   RAGO_BASE_URL     e.g. http://127.0.0.1:3000
//   RAGO_API_KEY      Rago Bearer key
//   SUB_PREFIX        subscription external_id prefix (default "sub_")

import http from 'node:http';
import { fileURLToPath } from 'node:url';

const PORT = Number(process.env.PORT || 8092);
const FORGE_BASE_URL = process.env.FORGE_BASE_URL || 'http://localhost:3210';
const FORGE_TOKEN = process.env.FORGE_TOKEN || '';
const RAGO_BASE_URL = process.env.RAGO_BASE_URL || 'http://127.0.0.1:3000';
const RAGO_API_KEY = process.env.RAGO_API_KEY || '';
const SUB_PREFIX = process.env.SUB_PREFIX || 'sub_';

// ---------------------------------------------------------------------------
// Pure helpers (exported for unit tests)
// ---------------------------------------------------------------------------

// Interpret an HTML-form / query truthy flag ("on", "true", "1", true).
export function truthy(v) {
  if (v === true) return true;
  if (v == null) return false;
  const s = String(v).toLowerCase();
  return s === 'on' || s === 'true' || s === '1' || s === 'yes';
}

// Classify an incoming request into an enforcement intent, or null to pass
// through untouched. Accepts both the API-prefixed and bare forms so the guard
// works whether it fronts /api/v1 or the mount root.
export function classify(method, url) {
  const path = String(url || '').split('?')[0];
  let m;
  if (method === 'POST' && (m = path.match(/^\/(?:api\/v1\/)?orgs\/([^/]+)\/repos$/))) {
    return { kind: 'org_create', owner: m[1], forgePath: `/api/v1/orgs/${m[1]}/repos`, method: 'POST' };
  }
  if (method === 'POST' && /^\/(?:api\/v1\/)?user\/repos$/.test(path)) {
    return { kind: 'user_create', forgePath: `/api/v1/user/repos`, method: 'POST' };
  }
  if (method === 'POST' && /^\/repo\/create$/.test(path)) {
    return { kind: 'web_create', forgePath: `/repo/create`, method: 'POST' };
  }
  if (method === 'PATCH' && (m = path.match(/^\/(?:api\/v1\/)?repos\/([^/]+)\/([^/]+)$/))) {
    return { kind: 'visibility', owner: m[1], repo: m[2], forgePath: `/api/v1/repos/${m[1]}/${m[2]}`, method: 'PATCH' };
  }
  return null;
}

// The single quota threshold decision, shared by every covered surface so all
// paths enforce identically. deps: { getLimit(owner), countPrivate(owner) }.
export async function evaluateQuota({ owner, willBePrivate }, deps) {
  if (!willBePrivate) return { action: 'forward' };
  const lim = await deps.getLimit(owner);
  if (!lim.ok) return { action: 'billing_unavailable', reason: lim.reason };
  if (!Number.isFinite(lim.limit)) return { action: 'forward' }; // unmetered
  const current = await deps.countPrivate(owner);
  if (current >= lim.limit) return { action: 'block', limit: lim.limit, current };
  return { action: 'forward', limit: lim.limit, current };
}

// ---------------------------------------------------------------------------
// Rago / Forge clients
// ---------------------------------------------------------------------------

export async function ragoPrivateRepoLimit(owner) {
  const res = await fetch(`${RAGO_BASE_URL}/api/v1/subscriptions/${SUB_PREFIX}${owner}/entitlements`, {
    headers: { Authorization: `Bearer ${RAGO_API_KEY}` },
  });
  if (!res.ok) return { ok: false, reason: `rago ${res.status}` };
  const body = await res.json();
  const feat = (body.entitlements || []).find((e) => e.code === 'private_repos');
  if (!feat) return { ok: true, limit: Infinity }; // no entitlement => unmetered
  const max = (feat.privileges || []).find((p) => p.code === 'max');
  return { ok: true, limit: max ? Number(max.value) : Infinity };
}

// Count an owner's private repos by name. Works for both orgs and users: tries
// the org endpoint first and falls back to the user endpoint on 404, so a
// personal account is counted correctly too.
export async function forgeCountPrivateRepos(owner) {
  const endpoints = [
    (p) => `${FORGE_BASE_URL}/api/v1/orgs/${owner}/repos?limit=50&page=${p}`,
    (p) => `${FORGE_BASE_URL}/api/v1/users/${owner}/repos?limit=50&page=${p}`,
  ];
  for (const build of endpoints) {
    let page = 1, count = 0, use = true;
    for (;;) {
      const res = await fetch(build(page), { headers: { Authorization: `token ${FORGE_TOKEN}` } });
      if (res.status === 404) { use = false; break; } // wrong owner-type, try next
      if (!res.ok) throw new Error(`forge repos ${res.status}`);
      const repos = await res.json();
      if (!Array.isArray(repos) || repos.length === 0) break;
      count += repos.filter((r) => r.private).length;
      if (repos.length < 50) break;
      page += 1;
    }
    if (use) return count;
  }
  return 0;
}

// Resolve the token's own username (for POST /user/repos, which creates under
// the authenticated user).
export async function resolveTokenUser() {
  const res = await fetch(`${FORGE_BASE_URL}/api/v1/user`, {
    headers: { Authorization: `token ${FORGE_TOKEN}` },
  });
  if (!res.ok) throw new Error(`forge /user ${res.status}`);
  const u = await res.json();
  return u.login || u.username;
}

// Resolve an owner *name* from the numeric uid supplied by the web create form.
// Forgejo has no public get-user-by-id, so we read owner.login off any repo the
// owner already has via the repo search API. Returns undefined when the owner
// has no repos yet (see the documented residual in the guard flow below).
export async function resolveOwnerNameByUid(uid) {
  const res = await fetch(`${FORGE_BASE_URL}/api/v1/repos/search?uid=${encodeURIComponent(uid)}&limit=1`, {
    headers: { Authorization: `token ${FORGE_TOKEN}` },
  });
  if (!res.ok) return undefined;
  const body = await res.json();
  const first = Array.isArray(body?.data) ? body.data[0] : undefined;
  return first?.owner?.login || first?.owner?.username;
}

// ---------------------------------------------------------------------------
// Request handling
// ---------------------------------------------------------------------------

function send(res, code, obj) {
  const b = JSON.stringify(obj);
  res.writeHead(code, { 'Content-Type': 'application/json' });
  res.end(b);
}

function blocked(owner, limit, current) {
  return {
    error: 'private_repo_quota_exceeded',
    message: `'${owner}' is at its plan limit of ${limit} private repositories (currently ${current}). Upgrade the plan to add more.`,
    limit, current,
  };
}

// Determine owner + whether this request results in a NEW private repo, per
// surface. Returns { owner, willBePrivate } or a { fail } sentinel.
async function resolveIntent(route, raw, headers) {
  if (route.kind === 'org_create') {
    const body = JSON.parse(raw || '{}');
    return { owner: route.owner, willBePrivate: body.private === true };
  }
  if (route.kind === 'user_create') {
    const body = JSON.parse(raw || '{}');
    const owner = await resolveTokenUser();
    return { owner, willBePrivate: body.private === true };
  }
  if (route.kind === 'web_create') {
    const form = new URLSearchParams(raw || '');
    const willBePrivate = truthy(form.get('private'));
    if (!willBePrivate) return { owner: undefined, willBePrivate: false };
    const owner = await resolveOwnerNameByUid(form.get('uid'));
    // Residual: a brand-new owner with zero repos can't be name-resolved here;
    // in that case they have 0 private repos, so only a limit of 0 could be
    // exceeded. Fail closed on that narrow case rather than silently allow.
    if (!owner) return { fail: { code: 402, body: {
      error: 'private_repo_quota_uncheckable',
      message: 'Cannot resolve repository owner to verify the private-repo plan limit. Create the repository as public, or contact support.',
    } } };
    return { owner, willBePrivate: true };
  }
  if (route.kind === 'visibility') {
    const body = JSON.parse(raw || '{}');
    // Only a transition TO private crosses the paid boundary.
    if (body.private !== true) return { owner: route.owner, willBePrivate: false };
    // If already private, this is a no-op boundary — don't double-count it.
    const cur = await fetch(`${FORGE_BASE_URL}/api/v1/repos/${route.owner}/${route.repo}`, {
      headers: { Authorization: `token ${FORGE_TOKEN}` },
    });
    if (cur.ok) {
      const repo = await cur.json();
      if (repo.private === true) return { owner: route.owner, willBePrivate: false };
    }
    return { owner: route.owner, willBePrivate: true };
  }
  return { owner: undefined, willBePrivate: false };
}

// Forward the (approved) request to rithub verbatim and mirror its response.
async function forward(route, raw, headers) {
  const out = { method: route.method };
  if (route.kind === 'web_create') {
    // Web UI is session-authenticated: pass the caller's cookies/content-type
    // through rather than swapping in the API token.
    out.headers = {
      'Content-Type': headers['content-type'] || 'application/x-www-form-urlencoded',
    };
    if (headers.cookie) out.headers.cookie = headers.cookie;
    out.body = raw;
    out.redirect = 'manual';
  } else {
    out.headers = {
      Authorization: `token ${FORGE_TOKEN}`,
      'Content-Type': headers['content-type'] || 'application/json',
    };
    out.body = raw;
  }
  return fetch(`${FORGE_BASE_URL}${route.forgePath}`, out);
}

export const server = http.createServer((req, res) => {
  const route = classify(req.method, req.url);
  if (!route) { res.writeHead(404); return res.end('not found'); }
  const chunks = [];
  req.on('data', (c) => chunks.push(c));
  req.on('end', async () => {
    const raw = Buffer.concat(chunks).toString('utf8');
    try {
      let intent;
      try {
        intent = await resolveIntent(route, raw, req.headers);
      } catch (e) {
        return send(res, 400, { error: 'bad_request', message: String(e) });
      }
      if (intent.fail) return send(res, intent.fail.code, intent.fail.body);

      const decision = await evaluateQuota(intent, {
        getLimit: ragoPrivateRepoLimit,
        countPrivate: forgeCountPrivateRepos,
      });
      if (decision.action === 'billing_unavailable') {
        return send(res, 502, { error: 'billing_unavailable', reason: decision.reason });
      }
      if (decision.action === 'block') {
        return send(res, 402, blocked(intent.owner, decision.limit, decision.current));
      }

      // Under limit (or public / unmetered) — forward verbatim.
      const fres = await forward(route, raw, req.headers);
      const text = await fres.text();
      const outHeaders = { 'Content-Type': fres.headers.get('content-type') || 'application/json' };
      const loc = fres.headers.get('location');
      if (loc) outHeaders.Location = loc;
      res.writeHead(fres.status, outHeaders);
      res.end(text);
    } catch (e) {
      send(res, 500, { error: 'guard_error', message: String(e) });
    }
  });
});

const isMain = process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1];
if (isMain) {
  server.listen(PORT, () => console.log(`rithub quota-guard on :${PORT} (forge=${FORGE_BASE_URL}, rago=${RAGO_BASE_URL})`));
}
