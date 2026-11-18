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

const RITHUB_BASE_URL = process.env.RITHUB_BASE_URL || "https://rithub.dev";
const SETTINGS_PAGE = readFileSync(join(dirname(fileURLToPath(import.meta.url)), "..", "public", "agent-tokens.html"), "utf8");

function bearerToken(req) {
  const header = req.headers["authorization"] || "";
  const match = /^Bearer\s+(.+)$/i.exec(header.trim());
  return match ? match[1].trim() : null;
}

function sendJson(res, status, body) {
  res.writeHead(status, { "content-type": "application/json" });
  res.end(JSON.stringify(body));
}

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
    if (!req.url || !req.url.startsWith("/mcp")) {
      sendJson(res, 404, { error: "not found" });
      return;
    }

    const token = bearerToken(req);
    if (!token) {
      sendJson(res, 401, {
        jsonrpc: "2.0",
        error: { code: -32001, message: "Missing Authorization: Bearer <rithub-access-token> header." },
        id: null,
      });
      return;
    }

    const built = await buildApiAndCtx(token, baseUrl);
    if (built.error) {
      sendJson(res, 401, { jsonrpc: "2.0", error: { code: -32001, message: built.error }, id: null });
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
