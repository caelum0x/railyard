// The server side of "assign to agent": once a repo owner calls
// enable_agent_on_repo, labelling any open issue "agent" makes this poller
// read the issue + repo, propose a fix via Claude, commit it on a new
// branch, and open a pull request that links the issue -- leaving a
// comment trail on the issue the whole way. Runs as its own process
// (bin/agent-worker.mjs), polling every AGENT_POLL_INTERVAL_MS (default
// 20s). Every write it makes goes through the exact same scope-guarded
// client (scopeGuard.mjs) a human-held agent token would be restricted by
// -- the worker cannot touch a repo, merge, or change settings any more
// than the token it is using would allow a human-held copy of it to.
import { readFileSync, writeFileSync, existsSync, mkdirSync, renameSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { makeClient } from "./rithubApi.mjs";
import { wrapClient } from "./scopeGuard.mjs";
import { listAllActive, decrypt } from "./agentTokens.mjs";
import { proposeFix } from "./claudeFix.mjs";

const DATA_DIR = process.env.RITHUB_MCP_DATA_DIR || join(dirname(dirname(fileURLToPath(import.meta.url))), "data");
const PROCESSED_PATH = join(DATA_DIR, "agent-processed.json");
const AGENT_LABEL = "agent";
const AGENT_LABEL_COLOR = "8957e5";
const AGENT_LABEL_DESCRIPTION = "A server-side agent will attempt to fix this issue and open a pull request.";

// Spend caps: every run is a paid model call. Issues over the cap are left
// unprocessed (not marked done), so they are picked up again the next UTC day.
const USAGE_PATH = join(DATA_DIR, "agent-usage.json");
const DAILY_MAX_TOTAL = Number(process.env.AGENT_DAILY_MAX_TOTAL) || 15;
const DAILY_MAX_PER_OWNER = Number(process.env.AGENT_DAILY_MAX_PER_OWNER) || 3;

function todayUtc() {
  return new Date().toISOString().slice(0, 10);
}

function readUsage() {
  const empty = { date: todayUtc(), total: 0, perOwner: {} };
  if (!existsSync(USAGE_PATH)) return empty;
  try {
    const u = JSON.parse(readFileSync(USAGE_PATH, "utf8"));
    return u.date === empty.date ? { ...empty, ...u, perOwner: { ...(u.perOwner || {}) } } : empty;
  } catch {
    return empty;
  }
}

function writeUsage(usage) {
  mkdirSync(DATA_DIR, { recursive: true });
  const tmp = `${USAGE_PATH}.tmp.${process.pid}.${Date.now()}`;
  writeFileSync(tmp, JSON.stringify(usage, null, 2) + "\n");
  renameSync(tmp, USAGE_PATH);
}

export function capReason(usage, owner) {
  if (usage.total >= DAILY_MAX_TOTAL) return `global daily cap ${DAILY_MAX_TOTAL} reached`;
  if ((usage.perOwner[owner] || 0) >= DAILY_MAX_PER_OWNER) return `daily cap ${DAILY_MAX_PER_OWNER} for ${owner} reached`;
  return null;
}

function recordRun(usage, owner) {
  return {
    ...usage,
    total: usage.total + 1,
    perOwner: { ...usage.perOwner, [owner]: (usage.perOwner[owner] || 0) + 1 },
  };
}

function readProcessed() {
  if (!existsSync(PROCESSED_PATH)) return {};
  try {
    return JSON.parse(readFileSync(PROCESSED_PATH, "utf8"));
  } catch {
    return {};
  }
}

function writeProcessed(state) {
  mkdirSync(DATA_DIR, { recursive: true });
  const tmp = `${PROCESSED_PATH}.tmp.${process.pid}.${Date.now()}`;
  writeFileSync(tmp, JSON.stringify(state, null, 2) + "\n");
  renameSync(tmp, PROCESSED_PATH);
}

function slug(text) {
  return (
    text
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, "-")
      .replace(/^-+|-+$/g, "")
      .slice(0, 40) || "fix"
  );
}

async function listTree(api, owner, repo, ref) {
  const tree = await api.get(`/repos/${owner}/${repo}/git/trees/${ref}`, { query: { recursive: "true", per_page: "1000" } });
  return (tree.tree || []).filter((e) => e.type === "blob");
}

/** Cheap keyword-overlap ranking -- no embeddings, just "does the file path mention a word from the issue text". Always keeps README as a fallback. */
export function pickRelevantFiles(entries, issueTitle, issueBody, max = 6) {
  const text = `${issueTitle} ${issueBody || ""}`.toLowerCase();
  const words = new Set(text.split(/[^a-z0-9]+/).filter((w) => w.length > 3));
  const scored = entries.map((entry) => {
    const name = entry.path.toLowerCase();
    let score = 0;
    for (const w of words) if (name.includes(w)) score += 2;
    if (/^readme/i.test(entry.path)) score += 1;
    return { entry, score };
  });
  scored.sort((a, b) => b.score - a.score);
  const picked = scored
    .filter((s) => s.score > 0)
    .slice(0, max)
    .map((s) => s.entry);
  if (picked.length === 0) {
    const readme = entries.find((e) => /^readme/i.test(e.path));
    if (readme) picked.push(readme);
  }
  return picked;
}

async function fetchFileText(api, owner, repo, entry) {
  try {
    const blob = await api.get(`/repos/${owner}/${repo}/git/blobs/${entry.sha}`);
    if (blob.encoding !== "base64") return null;
    const text = Buffer.from(blob.content, "base64").toString("utf8");
    if (text.includes("\u0000")) return null; // binary, skip
    return text.slice(0, 20_000);
  } catch {
    return null;
  }
}

async function ensureAgentLabel(api, owner, repo) {
  const labels = await api.get(`/repos/${owner}/${repo}/labels`).catch(() => []);
  if ((labels || []).some((l) => l.name.toLowerCase() === AGENT_LABEL)) return;
  await api.post(`/repos/${owner}/${repo}/labels`, { name: AGENT_LABEL, color: AGENT_LABEL_COLOR, description: AGENT_LABEL_DESCRIPTION });
}

async function processIssue(api, binding, issue, log) {
  const { repoOwner: owner, repoName: repo } = binding;
  const repoFullName = `${owner}/${repo}`;

  await api.post(`/repos/${owner}/${repo}/issues/${issue.number}/comments`, {
    body: "Rithub agent: starting work on this issue.",
  });

  const repoInfo = await api.get(`/repos/${owner}/${repo}`);
  const defaultBranch = repoInfo.default_branch || "main";
  const entries = await listTree(api, owner, repo, defaultBranch);
  const fileList = entries.map((e) => e.path);
  const relevant = pickRelevantFiles(entries, issue.title, issue.body);
  const fileContents = [];
  for (const entry of relevant) {
    const text = await fetchFileText(api, owner, repo, entry);
    if (text !== null) fileContents.push({ path: entry.path, content: text });
  }

  let fix;
  try {
    fix = await proposeFix({
      repoFullName,
      issueNumber: issue.number,
      issueTitle: issue.title,
      issueBody: issue.body,
      fileList,
      fileContents,
      defaultBranch,
    });
  } catch (err) {
    await api.post(`/repos/${owner}/${repo}/issues/${issue.number}/comments`, {
      body: `Rithub agent could not propose a fix for this issue automatically: ${err.message}`,
    });
    log(`${repoFullName}#${issue.number}: proposeFix failed: ${err.message}`);
    return { ok: false, reason: err.message };
  }

  const files = [];
  for (const f of fix.files) {
    const entry = { path: f.path, operation: f.operation };
    if (f.operation !== "delete") entry.content = f.content;
    if (f.operation !== "create") {
      const current = await api.get(`/repos/${owner}/${repo}/contents/${encodeURIComponent(f.path)}`, { query: { ref: defaultBranch } }).catch(() => null);
      if (current && !Array.isArray(current)) entry.sha = current.sha;
      else entry.operation = "create"; // model said update/delete but that path doesn't exist on the default branch
    }
    files.push(entry);
  }

  const branchName = `agent/issue-${issue.number}-${slug(fix.pr_title || issue.title)}`;
  let branchResult;
  try {
    branchResult = await api.post(`/repos/${owner}/${repo}/contents`, {
      branch: defaultBranch,
      new_branch: branchName,
      message: fix.commit_message || `Fix #${issue.number}`,
      files: files.map((f) => ({
        operation: f.operation,
        path: f.path,
        sha: f.sha,
        content: f.operation === "delete" ? undefined : Buffer.from(f.content, "utf8").toString("base64"),
      })),
    });
  } catch (err) {
    await api.post(`/repos/${owner}/${repo}/issues/${issue.number}/comments`, {
      body: `Rithub agent proposed a fix but could not commit it: ${err.message}`,
    });
    log(`${repoFullName}#${issue.number}: commit failed: ${err.message}`);
    return { ok: false, reason: err.message };
  }

  const prBody = `${fix.pr_body || fix.summary || ""}\n\nCloses #${issue.number}.\n\n_Opened automatically by the Rithub agent PR loop from issue #${issue.number}._`;
  const pr = await api.post(`/repos/${owner}/${repo}/pulls`, {
    head: branchName,
    base: defaultBranch,
    title: fix.pr_title || `Fix #${issue.number}: ${issue.title}`,
    body: prBody,
  });

  await api.post(`/repos/${owner}/${repo}/issues/${issue.number}/comments`, {
    body: `Rithub agent opened #${pr.number} to resolve this: ${pr.html_url}`,
  });
  await api.post(`/repos/${owner}/${repo}/issues/${pr.number}/comments`, {
    body: `Opened to resolve #${issue.number}.`,
  });

  log(`${repoFullName}#${issue.number}: opened PR #${pr.number} (commit ${branchResult?.commit?.sha || "?"})`);
  return { ok: true, prNumber: pr.number, prUrl: pr.html_url };
}

/** Runs exactly one poll cycle across every enabled repo. Exported directly so tests and a manual single-shot CLI run can call it without the infinite loop. */
export async function pollOnce({ baseUrl, log = () => {} } = {}) {
  const assignments = await listAllActive({ purpose: "assign-to-agent" });
  const byRepo = new Map();
  for (const a of assignments) {
    const key = `${a.repoOwner}/${a.repoName}`;
    const existing = byRepo.get(key);
    if (!existing || new Date(a.createdAt) > new Date(existing.createdAt)) byRepo.set(key, a);
  }

  const processed = readProcessed();
  let usage = readUsage();
  let changed = false;
  const results = [];

  for (const [repoFullName, record] of byRepo) {
    const binding = { repoOwner: record.repoOwner, repoName: record.repoName, scope: record.scope };
    let backingToken;
    try {
      backingToken = decrypt(record.encBackingToken);
    } catch (err) {
      log(`${repoFullName}: could not decrypt backing token, skipping (${err.message})`);
      continue;
    }
    const api = wrapClient(makeClient({ baseUrl, token: backingToken }), binding);

    try {
      await ensureAgentLabel(api, record.repoOwner, record.repoName);
    } catch (err) {
      log(`${repoFullName}: could not ensure "agent" label: ${err.message}`);
    }

    let issues;
    try {
      issues = await api.get(`/repos/${record.repoOwner}/${record.repoName}/issues`, { query: { state: "open", type: "issues", limit: "50" } });
    } catch (err) {
      log(`${repoFullName}: could not list issues: ${err.message}`);
      continue;
    }

    for (const issue of issues) {
      const labels = (issue.labels || []).map((l) => l.name.toLowerCase());
      if (!labels.includes(AGENT_LABEL)) continue;
      const key = `${repoFullName}#${issue.number}`;
      if (processed[key]) continue;
      const blocked = capReason(usage, record.repoOwner);
      if (blocked) {
        log(`${key}: skipped, ${blocked}`);
        continue;
      }
      usage = recordRun(usage, record.repoOwner);
      writeUsage(usage);
      const result = await processIssue(api, binding, issue, log);
      processed[key] = { ...result, at: new Date().toISOString() };
      results.push({ key, ...result });
      changed = true;
    }
  }

  if (changed) writeProcessed(processed);
  return { reposChecked: byRepo.size, results };
}

export async function runForever({ baseUrl, intervalMs = Number(process.env.AGENT_POLL_INTERVAL_MS) || 20_000, log = console.log } = {}) {
  for (;;) {
    try {
      await pollOnce({ baseUrl, log });
    } catch (err) {
      log(`agent-worker poll failed: ${err.message}`);
    }
    await new Promise((r) => setTimeout(r, intervalMs));
  }
}
