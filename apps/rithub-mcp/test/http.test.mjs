import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

// Static imports are hoisted above any other top-level statement in an ES
// module, so http.mjs (and the agentTokens.mjs DATA_DIR const it pulls in
// transitively) would already be evaluated before a plain `process.env...`
// assignment placed above it in this file ever ran. A dynamic import
// after setting the env avoids that trap.
const DATA_DIR = mkdtempSync(join(tmpdir(), "rithub-mcp-http-test-"));
process.env.RITHUB_MCP_DATA_DIR = DATA_DIR;
process.env.RITHUB_MCP_TOKEN_KEY = "33".repeat(32);
test.after(() => rmSync(DATA_DIR, { recursive: true, force: true }));

const { createHttpServer } = await import("../src/http.mjs");

function listen(server) {
  return new Promise((resolve) => server.listen(0, "127.0.0.1", () => resolve(server.address().port)));
}

test("healthz responds ok without auth", async () => {
  const server = createHttpServer({ baseUrl: "https://example.invalid" });
  const port = await listen(server);
  try {
    const res = await fetch(`http://127.0.0.1:${port}/healthz`);
    assert.equal(res.status, 200);
    const body = await res.json();
    assert.equal(body.ok, true);
  } finally {
    server.close();
  }
});

test("/mcp without a Bearer token is rejected with 401", async () => {
  const server = createHttpServer({ baseUrl: "https://example.invalid" });
  const port = await listen(server);
  try {
    const res = await fetch(`http://127.0.0.1:${port}/mcp`, { method: "POST", headers: { "content-type": "application/json" }, body: "{}" });
    assert.equal(res.status, 401);
  } finally {
    server.close();
  }
});

test("/mcp with an unknown agent-scoped token is rejected with 401 before any Gitea call", async () => {
  const server = createHttpServer({ baseUrl: "https://example.invalid" });
  const port = await listen(server);
  try {
    const res = await fetch(`http://127.0.0.1:${port}/mcp`, {
      method: "POST",
      headers: { "content-type": "application/json", authorization: "Bearer rtat_doesnotexist" },
      body: "{}",
    });
    assert.equal(res.status, 401);
    const body = await res.json();
    assert.match(body.error.message, /invalid, revoked, or expired/);
  } finally {
    server.close();
  }
});

test("GET /agent-tokens with no query serves the settings page without auth", async () => {
  const server = createHttpServer({ baseUrl: "https://example.invalid" });
  const port = await listen(server);
  try {
    const res = await fetch(`http://127.0.0.1:${port}/agent-tokens`);
    assert.equal(res.status, 200);
    const html = await res.text();
    assert.match(html, /New agent token/);
  } finally {
    server.close();
  }
});

test("GET /agent-tokens?owner=&repo= without a Bearer token is rejected with 401", async () => {
  const server = createHttpServer({ baseUrl: "https://example.invalid" });
  const port = await listen(server);
  try {
    const res = await fetch(`http://127.0.0.1:${port}/agent-tokens?owner=a&repo=b`);
    assert.equal(res.status, 401);
  } finally {
    server.close();
  }
});

test("POST /agent-tokens without a Bearer token is rejected with 401", async () => {
  const server = createHttpServer({ baseUrl: "https://example.invalid" });
  const port = await listen(server);
  try {
    const res = await fetch(`http://127.0.0.1:${port}/agent-tokens`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ owner: "a", repo: "b", scope: "pr" }),
    });
    assert.equal(res.status, 401);
  } finally {
    server.close();
  }
});
