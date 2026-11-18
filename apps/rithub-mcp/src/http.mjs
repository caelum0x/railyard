// Streamable-HTTP transport for the Rithub MCP server. One endpoint,
// POST/GET/DELETE /mcp per the MCP Streamable HTTP spec. Stateless: every
// request carries its own `Authorization: Bearer <rithub-token>`, so a
// fresh Server + Transport is built per request instead of keeping a
// session keyed by token in memory.
import http from "node:http";
import { StreamableHTTPServerTransport } from "@modelcontextprotocol/sdk/server/streamableHttp.js";

import { makeClient } from "./rithubApi.mjs";
import { createServer } from "./server.mjs";

const RITHUB_BASE_URL = process.env.RITHUB_BASE_URL || "https://rithub.dev";

function bearerToken(req) {
  const header = req.headers["authorization"] || "";
  const match = /^Bearer\s+(.+)$/i.exec(header.trim());
  return match ? match[1].trim() : null;
}

function sendJson(res, status, body) {
  res.writeHead(status, { "content-type": "application/json" });
  res.end(JSON.stringify(body));
}

export function createHttpServer({ baseUrl = RITHUB_BASE_URL } = {}) {
  return http.createServer(async (req, res) => {
    if (req.method === "GET" && req.url === "/healthz") {
      sendJson(res, 200, { ok: true });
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

    const api = makeClient({ baseUrl, token });
    const server = createServer(api);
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
