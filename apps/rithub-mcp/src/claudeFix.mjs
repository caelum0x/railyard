// Calls the Anthropic Messages API to turn one Rithub issue into a
// proposed code fix: a small set of file creates/updates/deletes plus a
// PR title/body/commit message. The model never gets write access itself
// -- it only returns a structured plan that agentWorker.mjs then applies
// through the same scope-guarded Rithub API client every other write in
// this service goes through.
const ANTHROPIC_URL = process.env.RITHUB_AGENT_ANTHROPIC_URL || "https://api.anthropic.com/v1/messages";
const ANTHROPIC_VERSION = "2023-06-01";
const DEFAULT_MODEL = process.env.RITHUB_AGENT_MODEL || "claude-sonnet-4-6";
const TIMEOUT_MS = 90_000;

export class ClaudeFixError extends Error {}

function apiKey() {
  return process.env.CLAUDE_API_KEY || process.env.ANTHROPIC_API_KEY || null;
}

const FIX_SCHEMA = {
  type: "object",
  additionalProperties: false,
  properties: {
    summary: { type: "string", description: "One or two sentences: what was wrong and what this fix does." },
    pr_title: { type: "string" },
    pr_body: { type: "string" },
    commit_message: { type: "string" },
    files: {
      type: "array",
      minItems: 1,
      maxItems: 12,
      items: {
        type: "object",
        additionalProperties: false,
        required: ["path", "operation"],
        properties: {
          path: { type: "string" },
          operation: { type: "string", enum: ["create", "update", "delete"] },
          content: { type: "string", description: "Full new file content as plain text. Required for create/update, omitted for delete." },
        },
      },
    },
  },
  required: ["summary", "pr_title", "pr_body", "commit_message", "files"],
};

function buildPrompt({ repoFullName, issueNumber, issueTitle, issueBody, fileList, fileContents, defaultBranch }) {
  const system =
    "You are an automated contributor fixing one real issue in a real git repo, " +
    "running inside Rithub's agent PR loop. You are given the issue text, a file " +
    "listing, and the content of a few files that look relevant. Propose the " +
    "smallest real, working change that addresses the issue -- not a rewrite, not " +
    "a placeholder, not a TODO comment. Each `files` entry must be a complete, " +
    "correct replacement of that file's content (not a diff/patch fragment). If " +
    "you cannot determine a safe concrete fix from the given context, make your " +
    "best real, reviewable attempt on the single most relevant file rather than " +
    "inventing unrelated files or doing nothing. Only create a new file if the " +
    "issue clearly calls for one that does not exist yet. You MUST answer only " +
    "by calling the propose_fix tool exactly once -- never reply with plain text.";

  const user =
    `Repo: ${repoFullName} (default branch: ${defaultBranch})\n\n` +
    `Issue #${issueNumber}: ${issueTitle}\n\n${issueBody || "(no description)"}\n\n` +
    `File listing (${fileList.length} files total, showing up to 400):\n${fileList.slice(0, 400).join("\n")}\n\n` +
    `Relevant file contents:\n\n${fileContents.map((f) => `--- ${f.path} ---\n${f.content}`).join("\n\n")}`;

  return { system, user };
}

export async function proposeFix(input) {
  const key = apiKey();
  if (!key) throw new ClaudeFixError("No CLAUDE_API_KEY/ANTHROPIC_API_KEY configured in this environment.");
  const { system, user } = buildPrompt(input);
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), TIMEOUT_MS);
  let res;
  try {
    res = await fetch(ANTHROPIC_URL, {
      method: "POST",
      headers: { "content-type": "application/json", "x-api-key": key, "anthropic-version": ANTHROPIC_VERSION },
      body: JSON.stringify({
        model: DEFAULT_MODEL,
        max_tokens: 4096,
        system,
        messages: [{ role: "user", content: user }],
        // Forced tool_choice ("tool"/"any") 400s on current models (e.g.
        // claude-sonnet-4-6) -- confirmed live 2026-11-19. Use "auto" + an
        // explicit system-prompt instruction instead (see the system prompt
        // above). Not using strict:true: FIX_SCHEMA's minItems/maxItems on
        // the `files` array aren't in the subset strict mode allows (also
        // confirmed live -- 400 "property 'maxItems' is not supported").
        tools: [{ name: "propose_fix", description: "Return the proposed fix for this issue.", input_schema: FIX_SCHEMA }],
        tool_choice: { type: "auto" },
      }),
      signal: controller.signal,
    });
  } catch (err) {
    throw new ClaudeFixError(`Anthropic API call failed: ${err.message}`);
  } finally {
    clearTimeout(timer);
  }
  const text = await res.text();
  if (!res.ok) throw new ClaudeFixError(`Anthropic API answered ${res.status}: ${text.slice(0, 500)}`);
  let body;
  try {
    body = JSON.parse(text);
  } catch {
    throw new ClaudeFixError("Anthropic API returned a non-JSON response.");
  }
  const toolUse = (body.content || []).find((b) => b.type === "tool_use" && b.name === "propose_fix");
  if (!toolUse || !toolUse.input) throw new ClaudeFixError("Model did not return a propose_fix tool call.");
  const fix = toolUse.input;
  if (!Array.isArray(fix.files) || fix.files.length === 0) throw new ClaudeFixError("Model returned no files to change.");
  for (const f of fix.files) {
    if (f.operation !== "delete" && typeof f.content !== "string") {
      throw new ClaudeFixError(`Model's proposed file ${f.path} is missing content for a ${f.operation} operation.`);
    }
  }
  return fix;
}
