import { test } from "node:test";
import assert from "node:assert/strict";

import { createServer } from "../src/server.mjs";

// The Server class keeps its registered handlers private, so the real way
// to exercise createServer's behavior end to end is a real client talking
// over a real transport -- the SDK ships an in-memory transport pair for
// exactly this.
import { InMemoryTransport } from "@modelcontextprotocol/sdk/inMemory.js";
import { Client } from "@modelcontextprotocol/sdk/client/index.js";

async function connectedClient(api, ctx) {
  const server = createServer(api, ctx);
  const [clientTransport, serverTransport] = InMemoryTransport.createLinkedPair();
  const client = new Client({ name: "test-client", version: "0.0.0" });
  await Promise.all([client.connect(clientTransport), server.connect(serverTransport)]);
  return { client, server };
}

test("an agent-scoped session (ctx.agentToken) cannot list or call ownerOnly tools", async () => {
  const api = { get: async () => ({ login: "bot" }) };
  const { client } = await connectedClient(api, { agentToken: true, repo: "alice/demo", scope: "pr" });
  try {
    const { tools } = await client.listTools();
    assert.ok(!tools.some((t) => t.name === "mint_agent_token"));
    assert.ok(tools.some((t) => t.name === "list_repos")); // ordinary tools stay visible

    const result = await client.callTool({ name: "mint_agent_token", arguments: { owner: "alice", repo: "demo", scope: "full" } });
    assert.equal(result.isError, true);
    assert.match(result.content[0].text, /requires your own full Rithub token/);
  } finally {
    await client.close();
  }
});

test("a caller's own full token (ctx.agentToken false) can see and call ownerOnly tools", async () => {
  const api = {
    get: async (path) => {
      if (path === "/user") return { login: "alice" };
      if (path === "/repos/alice/demo") return { permissions: { push: true } };
      throw new Error(`unexpected GET ${path}`);
    },
  };
  const { client } = await connectedClient(api, { agentToken: false, token: "real-token" });
  try {
    const { tools } = await client.listTools();
    assert.ok(tools.some((t) => t.name === "mint_agent_token"));

    const result = await client.callTool({ name: "mint_agent_token", arguments: { owner: "alice", repo: "demo", scope: "read" } });
    assert.equal(result.isError, undefined);
    assert.ok(result.structuredContent.token.startsWith("rtat_"));
  } finally {
    await client.close();
  }
});
