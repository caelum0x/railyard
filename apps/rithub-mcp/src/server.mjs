// Builds one MCP Server instance bound to a single caller's Rithub API
// client. Called fresh per HTTP request by http.mjs (stateless transport)
// since each request carries its own Bearer token.
import { Server } from "@modelcontextprotocol/sdk/server/index.js";
import { CallToolRequestSchema, ListToolsRequestSchema } from "@modelcontextprotocol/sdk/types.js";

import { TOOLS, ToolError } from "./tools.mjs";

export const VERSION = "0.1.0";

export function createServer(api, ctx = {}) {
  const server = new Server({ name: "rithub", version: VERSION }, { capabilities: { tools: {} } });

  server.setRequestHandler(ListToolsRequestSchema, async () => ({
    tools: TOOLS
      // An agent-scoped token's own MCP session never even lists the
      // token-management tools -- they would be refused anyway (see the
      // ownerOnly check below), but hiding them keeps the tool list
      // accurate for what the caller can actually do.
      .filter((t) => !(ctx.agentToken && t.ownerOnly))
      .map((t) => ({ name: t.name, title: t.title, description: t.description, inputSchema: t.inputSchema, annotations: { title: t.title, ...t.annotations } })),
  }));

  server.setRequestHandler(CallToolRequestSchema, async (req) => {
    const tool = TOOLS.find((t) => t.name === req.params.name);
    if (!tool) return { isError: true, content: [{ type: "text", text: `Unknown tool ${req.params.name}.` }] };
    if (ctx.agentToken && tool.ownerOnly) {
      return { isError: true, content: [{ type: "text", text: `${tool.name} requires your own full Rithub token, not an agent-scoped token -- this prevents an agent token from minting itself a broader one.` }] };
    }
    const args = req.params.arguments ?? {};
    try {
      const result = await tool.handler(api, args, ctx);
      return { content: [{ type: "text", text: JSON.stringify(result, null, 2) }], structuredContent: result };
    } catch (err) {
      if (err?.status) {
        const detail = typeof err.body === "string" ? err.body : err.body?.message || err.message;
        return { isError: true, content: [{ type: "text", text: `Rithub API answered ${err.status}: ${detail}` }] };
      }
      const message = err instanceof ToolError ? err.message : `Rithub MCP could not finish: ${err.message}`;
      return { isError: true, content: [{ type: "text", text: message }] };
    }
  });

  return server;
}
