// The 3 Forge `function` handlers behind the `action` modules listed under
// `rovo:mcp` in manifest.yml. Each is reachable two ways once the app is
// installed: a Rovo Studio agent calling the action directly, or any MCP
// client calling it as a tool at https://mcp.atlassian.com/forge/<appId>
// once an admin enables MCP exposure for this app.
//
// Forge action handlers receive `(payload, context)` where `payload` holds
// the declared `inputs` directly, and may return any JSON-serializable
// value or string (the Rovo runtime turns it into a natural-language reply;
// an MCP client sees the same JSON as the tool result).

import { searchCatalog, callTool } from './toolgateClient';
import { getIssueContext } from './jiraClient';

/** rovo:mcp tool: search_toolgate_catalog */
export async function searchCatalogAction(payload) {
  const { query } = payload;
  const results = await searchCatalog(query);
  return {
    query,
    count: results.length,
    results,
  };
}

/** rovo:mcp tool: call_toolgate_tool */
export async function callToolAction(payload) {
  const { toolId, input } = payload;
  let parsedInput;
  try {
    parsedInput = typeof input === 'string' ? JSON.parse(input) : input;
  } catch (e) {
    throw new Error(`"input" must be valid JSON matching ${toolId}'s input schema: ${e.message}`);
  }
  const result = await callTool(toolId, parsedInput);
  return {
    toolId,
    ok: true,
    data: result.data,
    meta: result.meta,
  };
}

/** rovo:mcp tool: summarize_issue_with_context */
export async function summarizeIssueAction(payload) {
  const { issueKey } = payload;
  const issue = await getIssueContext(issueKey);

  let context;
  let sourceTool;
  if (issue.url) {
    sourceTool = 'web.read.readable';
    const res = await callTool(sourceTool, { url: issue.url });
    context = res.data;
  } else {
    sourceTool = 'knowledge.wikipedia.summary';
    const res = await callTool(sourceTool, { title: issue.summary });
    context = res.data;
  }

  return {
    issueKey,
    summary: issue.summary,
    description: issue.description,
    sourceUrl: issue.url,
    sourceTool,
    context,
  };
}
