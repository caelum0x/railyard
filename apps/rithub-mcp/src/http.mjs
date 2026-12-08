// Streamable-HTTP transport for the Rithub MCP server. One endpoint,
// POST/GET/DELETE /mcp per the MCP Streamable HTTP spec. Stateless: every
// request carries its own `Authorization: Bearer <rithub-token>`, so a
// fresh Server + Transport is built per request instead of keeping a
// session keyed by token in memory.
//
// Two kinds of Bearer token are accepted on /mcp: a caller's own full
// Rithub access token (unchanged, full native permissions), or an
// `rtat_...` agent-scoped token minted by mint_agent_token/
// enable_agent_on_repo (looked up in agentTokens.mjs and wrapped by
// scopeGuard.mjs so it can only touch the one repo + scope it was minted
// for, using the real account token it was backed by).
//
// `/agent-tokens` is the plain-REST "simple settings page" companion to
// the same mint/list/revoke MCP tools, for a human with a browser instead
// of an MCP client: GET (no query) serves a one-screen form, GET
// ?owner=&repo= lists existing tokens, POST mints, DELETE /agent-tokens/:id
// revokes. All three JSON routes require the same `Authorization: Bearer
// <rithub-token>` header as /mcp.
import http from "node:http";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { StreamableHTTPServerTransport } from "@modelcontextprotocol/sdk/server/streamableHttp.js";

import { makeClient } from "./rithubApi.mjs";
import { createServer } from "./server.mjs";
import { lookupToken, TOKEN_PREFIX } from "./agentTokens.mjs";
import { wrapClient } from "./scopeGuard.mjs";
import { mintAgentToken, listAgentTokens, revokeAgentToken, ActionError } from "./agentTokenActions.mjs";
import { issueChallenge, verifyChallenge, checkRateLimit, provisionAgent, claimAgent, startEmailSignup, completeEmailSignup, SignupError } from "./agentSignup.mjs";
import { createHub, classifyEvent, readWebhookHeaders, verifySignature, resolveEventsSecret } from "./notificationStream.mjs";

const RITHUB_BASE_URL = process.env.RITHUB_BASE_URL || "https://rithub.dev";

// RIT-14: one hub per process, shared by every /webhooks/notify delivery and
// every /events subscriber this instance serves. Unlike the rest of this
// service (stateless, a fresh client built per request), the hub has to be
// long-lived -- it IS the in-memory pub/sub.
const notificationHub = createHub();

/** Built fresh per call (not cached) so a RITHUB_ADMIN_TOKEN set after boot (no restart) still takes effect. Null until the env var is set -- /agent-signup* then answers 503, same fail-closed shape as apps/console/lib/deps.ts's `gitea: null`. */
function adminClient(baseUrl) {
  const token = process.env.RITHUB_ADMIN_TOKEN;
  return token ? makeClient({ baseUrl, token }) : null;
}

function clientIp(req) {
  const forwarded = req.headers["x-forwarded-for"];
  if (typeof forwarded === "string" && forwarded.trim()) return forwarded.split(",")[0].trim();
  return req.socket?.remoteAddress || "unknown";
}

/** `npx rithub init` (packages/rithub-cli) and `POST /agent-signup` from any agent, no human, no session: issue a proof-of-work challenge, solve it, get an account. Not an MCP *tool* (every /mcp call already requires a Bearer token -- there is none yet here), so this is plain REST, same "companion route next to /mcp" shape as /agent-tokens above. */
async function handleAgentSignupRoute(req, res, baseUrl) {
  const url = new URL(req.url, "http://internal");
  const ip = clientIp(req);

  if (req.method === "GET" && url.pathname === "/agent-signup/challenge") {
    sendJson(res, 200, issueChallenge());
    return;
  }

  if (req.method === "POST" && url.pathname === "/agent-signup") {
    let body;
    try {
      body = await readJsonBody(req);
    } catch (err) {
      sendJson(res, err instanceof ActionError ? err.status : 400, { error: err.message });
      return;
    }
    const check = verifyChallenge(body.challenge, body.nonce);
    if (!check.ok) {
      sendJson(res, 400, { error: check.reason });
      return;
    }
    if (!checkRateLimit(ip)) {
      sendJson(res, 429, { error: "too many agent signups from this address in the last hour; try again later" });
      return;
    }
    try {
      const result = await provisionAgent({ admin: adminClient(baseUrl), baseUrl, repoName: body.repo_name, ip });
      sendJson(res, 201, result);
    } catch (err) {
      sendJson(res, err instanceof SignupError ? err.status : 500, { error: err.message });
    }
    return;
  }

  if (req.method === "POST" && url.pathname === "/agent-signup/email/start") {
    let body;
    try {
      body = await readJsonBody(req);
    } catch (err) {
      sendJson(res, err instanceof ActionError ? err.status : 400, { error: err.message });
      return;
    }
    try {
      const result = await startEmailSignup({ email: body.email, ip, qaBypassHeader: req.headers["x-rithub-qa-secret"] });
      sendJson(res, 202, result);
    } catch (err) {
      sendJson(res, err instanceof SignupError ? err.status : 500, { error: err.message });
    }
    return;
  }

  if (req.method === "POST" && url.pathname === "/agent-signup/email/verify") {
    let body;
    try {
      body = await readJsonBody(req);
    } catch (err) {
      sendJson(res, err instanceof ActionError ? err.status : 400, { error: err.message });
      return;
    }
    try {
      const result = await completeEmailSignup({ admin: adminClient(baseUrl), baseUrl, email: body.email, code: body.code, repoName: body.repo_name, ip });
      sendJson(res, 201, result);
    } catch (err) {
      sendJson(res, err instanceof SignupError ? err.status : 500, { error: err.message });
    }
    return;
  }

  if (req.method === "POST" && url.pathname === "/agent-signup/claim") {
    let body;
    try {
      body = await readJsonBody(req);
    } catch (err) {
      sendJson(res, err instanceof ActionError ? err.status : 400, { error: err.message });
      return;
    }
    const token = bearerToken(req) || body.token;
    try {
      const result = await claimAgent({ admin: adminClient(baseUrl), baseUrl, token, email: body.email, ip });
      sendJson(res, 200, result);
    } catch (err) {
      sendJson(res, err instanceof SignupError ? err.status : 500, { error: err.message });
    }
    return;
  }

  sendJson(res, 404, { error: "not found" });
}
const SETTINGS_PAGE = readFileSync(join(dirname(fileURLToPath(import.meta.url)), "..", "public", "agent-tokens.html"), "utf8");

function bearerToken(req) {
  const header = req.headers["authorization"] || "";
  const match = /^Bearer\s+(.+)$/i.exec(header.trim());
  return match ? match[1].trim() : null;
}

function sendJson(res, status, body, extraHeaders) {
  res.writeHead(status, { "content-type": "application/json", ...extraHeaders });
  res.end(JSON.stringify(body));
}

// RIT-ACT 2026-12-01: per the MCP Authorization spec (2025-06-18
// revision), a 401 on the protected resource (/mcp) must point a
// compliant client at its Protected Resource Metadata (RFC 9728) so it
// can discover the authorization server and connect without ever being
// handed a token out of band. apps/rithub-mcp-oauth serves that document
// (and the authorization server metadata, registration/authorize/token
// endpoints it points to); this is the one line that ties /mcp to it.
// Deliberately PUBLIC_BASE_URL, not RITHUB_BASE_URL -- this service's
// RITHUB_BASE_URL is the internal loopback address it calls the real API
// on (http://127.0.0.1:3350, see ecosystem.config.cjs), which a remote
// MCP client obviously can't resolve. Same env var + fallback
// apps/rithub-mcp's own src/agentSignup.mjs already uses for this exact
// "need the real public hostname" need.
const PUBLIC_BASE_URL = (process.env.RITHUB_PUBLIC_BASE_URL || "https://rithub.dev").replace(/\/+$/, "");
const RESOURCE_METADATA_HEADER = {
  "www-authenticate": `Bearer resource_metadata="${PUBLIC_BASE_URL}/.well-known/oauth-protected-resource"`,
};

async function readJsonBody(req) {
  const chunks = [];
  for await (const chunk of req) chunks.push(chunk);
  const text = Buffer.concat(chunks).toString("utf8");
  if (!text) return {};
  try {
    return JSON.parse(text);
  } catch {
    throw new ActionError("Invalid JSON body.", 400);
  }
}

/** Builds the {api, ctx} pair for one /mcp request, resolving an agent-scoped token to its bound repo + scope first if that's what was presented. */
async function buildApiAndCtx(token, baseUrl) {
  if (token.startsWith(TOKEN_PREFIX)) {
    const record = await lookupToken(token);
    if (!record) return { error: "This agent-scoped token is invalid, revoked, or expired." };
    const api = wrapClient(makeClient({ baseUrl, token: record.backingToken }), { repoOwner: record.repoOwner, repoName: record.repoName, scope: record.scope });
    return { api, ctx: { token: record.backingToken, baseUrl, agentToken: true, repo: `${record.repoOwner}/${record.repoName}`, scope: record.scope } };
  }
  return { api: makeClient({ baseUrl, token }), ctx: { token, baseUrl, agentToken: false } };
}

async function handleAgentTokensRoute(req, res, baseUrl) {
  const url = new URL(req.url, "http://internal");

  if (req.method === "GET" && url.pathname === "/agent-tokens" && !url.searchParams.get("owner")) {
    res.writeHead(200, { "content-type": "text/html; charset=utf-8" });
    res.end(SETTINGS_PAGE);
    return;
  }

  const token = bearerToken(req);
  if (!token) {
    sendJson(res, 401, { error: "Missing Authorization: Bearer <rithub-access-token> header." });
    return;
  }
  const api = makeClient({ baseUrl, token });

  try {
    if (req.method === "GET" && url.pathname === "/agent-tokens") {
      const tokens = await listAgentTokens(api, { owner: url.searchParams.get("owner"), repo: url.searchParams.get("repo") });
      sendJson(res, 200, { tokens });
      return;
    }
    if (req.method === "POST" && url.pathname === "/agent-tokens") {
      const body = await readJsonBody(req);
      const result = await mintAgentToken(api, token, { owner: body.owner, repo: body.repo, scope: body.scope, ttlHours: body.ttl_hours, label: body.label });
      sendJson(res, 201, { ...result, note: "Store this token now -- it will not be shown again." });
      return;
    }
    if (req.method === "DELETE" && url.pathname.startsWith("/agent-tokens/")) {
      const id = decodeURIComponent(url.pathname.slice("/agent-tokens/".length));
      const result = await revokeAgentToken(api, { id });
      sendJson(res, 200, result);
      return;
    }
  } catch (err) {
    sendJson(res, err instanceof ActionError ? err.status : 500, { error: err.message });
    return;
  }
  sendJson(res, 404, { error: "not found" });
}

/**
 * RIT-14 push half: the engine's own repo/org webhook, registered once per
 * repo (point it at this route, content type JSON, HMAC-SHA256 secret),
 * lands here. Verified against the per-repo secret (RITHUB_EVENTS_WEBHOOK_SECRET_MAP,
 * falling back to the single-tenant RITHUB_EVENTS_WEBHOOK_SECRET), normalized by
 * classifyEvent, and broadcast to every /events subscriber for that repo.
 * Always 200s on a recognized-but-unmapped event type (nothing to publish,
 * not an error) so the engine never retries/disables the webhook over an
 * event this stream simply doesn't carry.
 */
async function handleWebhookNotifyRoute(req, res) {
  const chunks = [];
  for await (const chunk of req) chunks.push(chunk);
  const raw = Buffer.concat(chunks).toString("utf8");
  let payload;
  try {
    payload = raw ? JSON.parse(raw) : {};
  } catch {
    sendJson(res, 400, { error: "invalid JSON body" });
    return;
  }
  const { eventType, deliveryId, signature } = readWebhookHeaders(req.headers);
  const repo = payload?.repository?.full_name || "";
  const secret = resolveEventsSecret(repo, process.env);
  if (secret === undefined) {
    sendJson(res, 401, { error: `no events webhook secret configured for ${repo || "this repo"}` });
    return;
  }
  if (!verifySignature(raw, signature, secret)) {
    sendJson(res, 401, { error: "bad signature" });
    return;
  }
  const event = classifyEvent(eventType, payload, { deliveryId, receivedAt: new Date().toISOString() });
  if (!event || !event.repo) {
    sendJson(res, 200, { received: true, published: false });
    return;
  }
  const sent = notificationHub.publish(event.repo, event);
  sendJson(res, 200, { received: true, published: true, id: event.id, kind: event.kind, subscribers_notified: sent });
}

/**
 * RIT-14 subscriber side: GET /events?owner=&repo= opens a Server-Sent
 * Events stream of that repo's normalized notification events, each with a
 * `received_at` timestamp, as they're published by handleWebhookNotifyRoute
 * above. Requires the caller's own Rithub Bearer token (same header as
 * /mcp) and verifies -- with one real API call -- that token can actually
 * read the repo before subscribing it, so this never leaks another
 * account's private-repo activity. `owner`+`repo` are both required: a
 * global, unscoped firehose would have the same leak with no per-event way
 * to re-check every subscriber's access on every publish.
 */
async function handleEventsRoute(req, res, baseUrl) {
  const url = new URL(req.url, "http://internal");
  const owner = url.searchParams.get("owner");
  const repo = url.searchParams.get("repo");
  if (!owner || !repo) {
    sendJson(res, 400, { error: "owner and repo query params are both required." });
    return;
  }
  const token = bearerToken(req);
  if (!token) {
    sendJson(res, 401, { error: "Missing Authorization: Bearer <rithub-access-token> header." }, RESOURCE_METADATA_HEADER);
    return;
  }
  const built = await buildApiAndCtx(token, baseUrl);
  if (built.error) {
    sendJson(res, 401, { error: built.error }, RESOURCE_METADATA_HEADER);
    return;
  }
  try {
    await built.api.get(`/repos/${owner}/${repo}`);
  } catch (err) {
    sendJson(res, err?.status === 404 ? 404 : 403, { error: `cannot read ${owner}/${repo} with this token` });
    return;
  }

  const fullName = `${owner}/${repo}`;
  res.writeHead(200, {
    "content-type": "text/event-stream",
    "cache-control": "no-cache",
    connection: "keep-alive",
    "x-accel-buffering": "no",
  });
  res.write(": connected\n\n");
  const lastEventId = req.headers["last-event-id"];
  const unsubscribe = notificationHub.subscribe(fullName, res, { lastEventId: Array.isArray(lastEventId) ? lastEventId[0] : lastEventId });
  const heartbeat = setInterval(() => {
    try {
      res.write(": ping\n\n");
    } catch {
      clearInterval(heartbeat);
    }
  }, 25_000);
  req.on("close", () => {
    clearInterval(heartbeat);
    unsubscribe();
  });
}

export function createHttpServer({ baseUrl = RITHUB_BASE_URL } = {}) {
  return http.createServer(async (req, res) => {
    if (req.method === "GET" && req.url === "/healthz") {
      sendJson(res, 200, { ok: true });
      return;
    }
    if (req.url && req.url.startsWith("/agent-tokens")) {
      try {
        await handleAgentTokensRoute(req, res, baseUrl);
      } catch (err) {
        if (!res.headersSent) sendJson(res, 500, { error: `Internal error: ${err.message}` });
      }
      return;
    }
    if (req.url && req.url.startsWith("/agent-signup")) {
      try {
        await handleAgentSignupRoute(req, res, baseUrl);
      } catch (err) {
        if (!res.headersSent) sendJson(res, 500, { error: `Internal error: ${err.message}` });
      }
      return;
    }
    if (req.method === "POST" && req.url && req.url.startsWith("/webhooks/notify")) {
      try {
        await handleWebhookNotifyRoute(req, res);
      } catch (err) {
        if (!res.headersSent) sendJson(res, 500, { error: `Internal error: ${err.message}` });
      }
      return;
    }
    if (req.method === "GET" && req.url && req.url.startsWith("/events")) {
      try {
        await handleEventsRoute(req, res, baseUrl);
      } catch (err) {
        if (!res.headersSent) sendJson(res, 500, { error: `Internal error: ${err.message}` });
      }
      return;
    }
    if (!req.url || !req.url.startsWith("/mcp")) {
      sendJson(res, 404, { error: "not found" });
      return;
    }

    const token = bearerToken(req);
    if (!token) {
      sendJson(
        res,
        401,
        {
          jsonrpc: "2.0",
          error: { code: -32001, message: "Missing Authorization: Bearer <rithub-access-token> header." },
          id: null,
        },
        RESOURCE_METADATA_HEADER,
      );
      return;
    }

    const built = await buildApiAndCtx(token, baseUrl);
    if (built.error) {
      sendJson(res, 401, { jsonrpc: "2.0", error: { code: -32001, message: built.error }, id: null }, RESOURCE_METADATA_HEADER);
      return;
    }

    const server = createServer(built.api, built.ctx);
    const transport = new StreamableHTTPServerTransport({ sessionIdGenerator: undefined });

    res.on("close", () => {
      transport.close().catch(() => {});
      server.close().catch(() => {});
    });

    try {
      await server.connect(transport);
      await transport.handleRequest(req, res);
    } catch (err) {
      if (!res.headersSent) {
        sendJson(res, 500, { jsonrpc: "2.0", error: { code: -32603, message: `Internal error: ${err.message}` }, id: null });
      }
    }
  });
}

export function start(port = Number(process.env.PORT) || 3351, host = process.env.HOST || "127.0.0.1") {
  const server = createHttpServer({});
  server.listen(port, host, () => {
    // eslint-disable-next-line no-console
    console.log(`rithub-mcp listening on http://${host}:${port}/mcp`);
  });
  return server;
}
