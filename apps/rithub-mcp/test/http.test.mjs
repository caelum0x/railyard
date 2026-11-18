import { test } from "node:test";
import assert from "node:assert/strict";

import { createHttpServer } from "../src/http.mjs";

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
