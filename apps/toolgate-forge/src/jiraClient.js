// Thin helpers over Forge's Jira REST bridge (`requestJira`), scoped by
// `read:jira-work` / `write:jira-work` in manifest.yml. Real Jira Cloud REST
// API v3 (fields come back in Atlassian Document Format).

import api, { route } from '@forge/api';

/** Issue summary + description (as plain text) + the issue's own URL. */
export async function getIssueContext(issueKey) {
  const res = await api
    .asApp()
    .requestJira(route`/rest/api/3/issue/${issueKey}?fields=summary,description`);
  if (!res.ok) {
    throw new Error(`Jira GET issue ${issueKey} failed: ${res.status}`);
  }
  const issue = await res.json();
  const summary = issue.fields?.summary || '';
  const description = adfToPlainText(issue.fields?.description);
  const text = `${summary}\n${description}`;
  return {
    issueKey,
    summary,
    description,
    url: firstHttpsUrl(text),
  };
}

/** Posts a plain-text comment (wrapped as ADF) on a real issue. */
export async function postComment(issueKey, text) {
  const res = await api.asApp().requestJira(route`/rest/api/3/issue/${issueKey}/comment`, {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({
      body: textToAdf(text),
    }),
  });
  if (!res.ok) {
    const body = await res.text().catch(() => '');
    throw new Error(`Jira POST comment on ${issueKey} failed: ${res.status} ${body}`);
  }
  return res.json();
}

/** Minimal plain-text -> ADF document: one paragraph per non-empty line. */
export function textToAdf(text) {
  const lines = String(text || '').split('\n').filter((l) => l.length > 0);
  return {
    type: 'doc',
    version: 1,
    content: lines.length
      ? lines.map((line) => ({
          type: 'paragraph',
          content: [{ type: 'text', text: line }],
        }))
      : [{ type: 'paragraph', content: [] }],
  };
}

/** Minimal ADF -> plain text: concatenates every `text` node, depth-first. */
export function adfToPlainText(adf) {
  if (!adf || typeof adf !== 'object') return '';
  const parts = [];
  const walk = (node) => {
    if (!node) return;
    if (typeof node.text === 'string') parts.push(node.text);
    if (Array.isArray(node.content)) node.content.forEach(walk);
  };
  walk(adf);
  return parts.join(' ');
}

/** The first `https://` URL found in a block of text, if any. */
export function firstHttpsUrl(text) {
  const match = String(text || '').match(/https:\/\/[^\s)"'>]+/);
  return match ? match[0] : null;
}
