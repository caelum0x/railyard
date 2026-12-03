// Backend resolver for the jira:issuePanel UI Kit module (manifest.yml:
// jira:issuePanel[0].resolver.function = issue-panel-resolver). Every
// function here runs server-side in Atlassian's cloud and is reachable from
// the frontend only via `invoke('<name>', payload)`.

import Resolver from '@forge/resolver';
import { getIssueContext, postComment } from './jiraClient';
import { searchCatalog, callTool } from './toolgateClient';

const resolver = new Resolver();

resolver.define('getIssueContext', async (req) => {
  const { issueKey } = req.payload;
  return getIssueContext(issueKey);
});

resolver.define('searchCatalog', async (req) => {
  const { query } = req.payload;
  return { results: await searchCatalog(query) };
});

/**
 * Runs one real Toolgate tool against a user-supplied input, then posts the
 * real result as a comment on the issue it was run from. This is the
 * issue-panel half of "Toolgate for Jira": pull external context into an
 * issue through Toolgate's real catalog.
 */
resolver.define('runToolAndComment', async (req) => {
  const { issueKey, toolId, input } = req.payload;
  const result = await callTool(toolId, input);
  const lines = [
    `Toolgate ran \`${toolId}\` (via toolgate.scribase.com) for this issue.`,
    `Cost: ${result.meta?.cost_micros ?? 0} micro-USD via ${result.meta?.provider || 'unknown'}.`,
    '',
    JSON.stringify(result.data, null, 2),
  ];
  const comment = await postComment(issueKey, lines.join('\n'));
  return { result, commentId: comment.id };
});

export const handler = resolver.getDefinitions();
