// Rithub MCP tools. Every tool is a thin proxy over the live Rithub REST
// API (apps/rithub-mcp/src/rithubApi.mjs) using the caller's own Bearer
// token -- no credential lives in this service. Shapes follow the
// pattern already proven in packages/mcp/src/tools.mjs (readOnlyHint /
// destructiveHint annotations, a ToolError class, JSON schema input).
//
// The five token-management tools at the bottom (mint/list/revoke an
// agent-scoped token, enable/disable the agent PR loop) are marked
// `ownerOnly: true` and are refused by server.mjs whenever the caller
// authenticated with an agent-scoped token itself (ctx.agentToken) --
// otherwise a "pr"-scope agent token could mint itself a "full"-scope
// token for the same repo and escalate past the fence it was handed in.

import { mintAgentToken, listAgentTokens, revokeAgentToken, enableAgentOnRepo, disableAgentOnRepo, ActionError } from "./agentTokenActions.mjs";
import { SCOPES } from "./agentTokens.mjs";

export class ToolError extends Error {}

function unwrapActionError(err) {
  if (err instanceof ActionError) throw new ToolError(err.message);
  throw err;
}

const OWNER = { type: "string", description: "Repo owner (user or org login)" };
const REPO = { type: "string", description: "Repo name" };
const INDEX = { type: "integer", minimum: 1, description: "Issue or pull request number" };

const readOnly = { readOnlyHint: true, destructiveHint: false, idempotentHint: true, openWorldHint: false };
const writes = { readOnlyHint: false, destructiveHint: false, idempotentHint: false, openWorldHint: false };
const destructive = { readOnlyHint: false, destructiveHint: true, idempotentHint: false, openWorldHint: false };

function b64(str) {
  return Buffer.from(str, "utf8").toString("base64");
}
function fromB64(str) {
  return Buffer.from(str, "base64").toString("utf8");
}

async function listTreeRecursive(api, owner, repo, ref) {
  const refInfo = await api.get(`/repos/${owner}/${repo}/branches/${encodeURIComponent(ref)}`).catch(() => null);
  const sha = refInfo?.commit?.id || ref;
  const tree = await api.get(`/repos/${owner}/${repo}/git/trees/${sha}`, { query: { recursive: "true", per_page: "1000" } });
  return (tree.tree || []).filter((e) => e.type === "blob");
}

export const TOOLS = [
  {
    name: "list_repos",
    title: "List repos",
    description: "Lists repos visible to the caller's token. Pass `owner` to list a specific user's or org's repos; omit it to list the caller's own repos (including private ones the token can see).",
    inputSchema: { type: "object", additionalProperties: false, properties: { owner: OWNER, query: { type: "string", description: "Optional text filter on repo name" }, limit: { type: "integer", minimum: 1, maximum: 50, default: 20 } } },
    annotations: readOnly,
    async handler(api, args) {
      const limit = args.limit ?? 20;
      let repos;
      if (args.owner) {
        repos = await api.get(`/users/${encodeURIComponent(args.owner)}/repos`, { query: { limit: String(limit) } });
      } else if (args.query) {
        const res = await api.get("/repos/search", { query: { q: args.query, limit: String(limit) } });
        repos = res.data || [];
      } else {
        repos = await api.get("/user/repos", { query: { limit: String(limit) } });
      }
      return {
        repos: repos.slice(0, limit).map((r) => ({
          full_name: r.full_name,
          private: r.private,
          default_branch: r.default_branch,
          description: r.description,
          html_url: r.html_url,
          clone_url: r.clone_url,
          empty: r.empty,
        })),
      };
    },
  },
  {
    name: "create_repo",
    title: "Create repo",
    description: "Creates a new repo under the caller's account.",
    inputSchema: { type: "object", additionalProperties: false, required: ["name"], properties: { name: REPO, description: { type: "string" }, private: { type: "boolean", default: false }, auto_init: { type: "boolean", default: true, description: "Initialize with a README and a default branch" } } },
    annotations: writes,
    async handler(api, args) {
      const repo = await api.post("/user/repos", { name: args.name, description: args.description ?? "", private: !!args.private, auto_init: args.auto_init !== false });
      return { full_name: repo.full_name, html_url: repo.html_url, default_branch: repo.default_branch, clone_url: repo.clone_url };
    },
  },
  {
    name: "get_file",
    title: "Get file",
    description: "Reads one file's content from a repo at a ref (branch, tag or commit SHA). Returns text content inline for files under ~200KB; larger files return metadata and a direct download URL instead.",
    inputSchema: { type: "object", additionalProperties: false, required: ["owner", "repo", "path"], properties: { owner: OWNER, repo: REPO, path: { type: "string" }, ref: { type: "string", description: "Branch, tag or commit SHA; defaults to the repo's default branch" } } },
    annotations: readOnly,
    async handler(api, args) {
      const file = await api.get(`/repos/${args.owner}/${args.repo}/contents/${encodeURIComponent(args.path)}`, { query: { ref: args.ref } });
      if (Array.isArray(file)) throw new ToolError(`${args.path} is a directory, not a file.`);
      if (file.size > 200_000) {
        return { path: file.path, sha: file.sha, size: file.size, truncated: true, download_url: file.download_url };
      }
      const content = file.encoding === "base64" ? fromB64(file.content) : file.content;
      return { path: file.path, sha: file.sha, size: file.size, content };
    },
  },
  {
    name: "search_code",
    title: "Search code",
    description: "Greps file contents in one repo at a ref for a substring (case-insensitive). Scans up to `max_files` text files (default 300) under `path_prefix` if given; returns matching paths with line numbers and a short snippet. Best for scoped searches (a path prefix or a repo with a few hundred files), not whole-monorepo audits.",
    inputSchema: {
      type: "object",
      additionalProperties: false,
      required: ["owner", "repo", "query"],
      properties: {
        owner: OWNER,
        repo: REPO,
        query: { type: "string", minLength: 1 },
        ref: { type: "string" },
        path_prefix: { type: "string" },
        max_files: { type: "integer", minimum: 1, maximum: 1000, default: 300 },
        max_matches: { type: "integer", minimum: 1, maximum: 200, default: 50 },
      },
    },
    annotations: readOnly,
    async handler(api, args) {
      const ref = args.ref || (await api.get(`/repos/${args.owner}/${args.repo}`)).default_branch;
      const entries = await listTreeRecursive(api, args.owner, args.repo, ref);
      const prefix = args.path_prefix ? args.path_prefix.replace(/^\/+/, "") : null;
      const maxFiles = args.max_files ?? 300;
      const maxMatches = args.max_matches ?? 50;
      const candidates = entries.filter((e) => (!prefix || e.path.startsWith(prefix)) && e.size < 400_000).slice(0, maxFiles);
      const needle = args.query.toLowerCase();
      const matches = [];
      let scanned = 0;
      for (const entry of candidates) {
        if (matches.length >= maxMatches) break;
        scanned++;
        let blob;
        try {
          blob = await api.get(`/repos/${args.owner}/${args.repo}/git/blobs/${entry.sha}`);
        } catch {
          continue;
        }
        if (blob.encoding !== "base64") continue;
        let text;
        try {
          text = fromB64(blob.content);
        } catch {
          continue;
        }
        if (text.includes("\u0000")) continue; // binary, skip
        const lines = text.split("\n");
        for (let i = 0; i < lines.length && matches.length < maxMatches; i++) {
          if (lines[i].toLowerCase().includes(needle)) {
            matches.push({ path: entry.path, line: i + 1, text: lines[i].trim().slice(0, 300) });
          }
        }
      }
      return { ref, files_scanned: scanned, files_total: entries.length, truncated: candidates.length < entries.filter((e) => !prefix || e.path.startsWith(prefix)).length, matches };
    },
  },
  {
    name: "list_issues",
    title: "List issues",
    description: "Lists issues in a repo (not pull requests).",
    inputSchema: { type: "object", additionalProperties: false, required: ["owner", "repo"], properties: { owner: OWNER, repo: REPO, state: { type: "string", enum: ["open", "closed", "all"], default: "open" }, limit: { type: "integer", minimum: 1, maximum: 50, default: 20 } } },
    annotations: readOnly,
    async handler(api, args) {
      const issues = await api.get(`/repos/${args.owner}/${args.repo}/issues`, { query: { state: args.state ?? "open", type: "issues", limit: String(args.limit ?? 20) } });
      return { issues: issues.map((i) => ({ number: i.number, title: i.title, state: i.state, html_url: i.html_url, body: (i.body || "").slice(0, 2000), labels: (i.labels || []).map((l) => l.name), created_at: i.created_at })) };
    },
  },
  {
    name: "create_issue",
    title: "Create issue",
    description: "Opens a new issue in a repo.",
    inputSchema: { type: "object", additionalProperties: false, required: ["owner", "repo", "title"], properties: { owner: OWNER, repo: REPO, title: { type: "string", minLength: 1 }, body: { type: "string" } } },
    annotations: writes,
    async handler(api, args) {
      const issue = await api.post(`/repos/${args.owner}/${args.repo}/issues`, { title: args.title, body: args.body ?? "" });
      return { number: issue.number, html_url: issue.html_url };
    },
  },
  {
    name: "comment_issue",
    title: "Comment on issue or PR",
    description: "Adds a comment to an issue or pull request (pull requests are issues under the hood, same endpoint).",
    inputSchema: { type: "object", additionalProperties: false, required: ["owner", "repo", "index", "body"], properties: { owner: OWNER, repo: REPO, index: INDEX, body: { type: "string", minLength: 1 } } },
    annotations: writes,
    async handler(api, args) {
      const comment = await api.post(`/repos/${args.owner}/${args.repo}/issues/${args.index}/comments`, { body: args.body });
      return { id: comment.id, html_url: comment.html_url };
    },
  },
  {
    name: "list_pull_requests",
    title: "List pull requests",
    description: "Lists pull requests in a repo.",
    inputSchema: { type: "object", additionalProperties: false, required: ["owner", "repo"], properties: { owner: OWNER, repo: REPO, state: { type: "string", enum: ["open", "closed", "all"], default: "open" }, limit: { type: "integer", minimum: 1, maximum: 50, default: 20 } } },
    annotations: readOnly,
    async handler(api, args) {
      const prs = await api.get(`/repos/${args.owner}/${args.repo}/pulls`, { query: { state: args.state ?? "open", limit: String(args.limit ?? 20) } });
      return { pull_requests: prs.map((p) => ({ number: p.number, title: p.title, state: p.state, head: p.head?.ref, base: p.base?.ref, mergeable: p.mergeable, html_url: p.html_url })) };
    },
  },
  {
    name: "get_pull_request_diff",
    title: "Get pull request diff",
    description: "Returns the unified diff for a pull request (truncated to ~200KB).",
    inputSchema: { type: "object", additionalProperties: false, required: ["owner", "repo", "index"], properties: { owner: OWNER, repo: REPO, index: INDEX } },
    annotations: readOnly,
    async handler(api, args) {
      const diff = await api.raw(`/repos/${args.owner}/${args.repo}/pulls/${args.index}.diff`);
      const truncated = diff.length > 200_000;
      return { diff: truncated ? diff.slice(0, 200_000) : diff, truncated };
    },
  },
  {
    name: "create_pull_request",
    title: "Create pull request",
    description: "Opens a pull request from an existing branch (`head`) into `base` (defaults to the repo's default branch).",
    inputSchema: {
      type: "object",
      additionalProperties: false,
      required: ["owner", "repo", "head", "title"],
      properties: { owner: OWNER, repo: REPO, head: { type: "string", description: "Source branch" }, base: { type: "string", description: "Target branch; defaults to the repo default branch" }, title: { type: "string", minLength: 1 }, body: { type: "string" } },
    },
    annotations: writes,
    async handler(api, args) {
      const base = args.base || (await api.get(`/repos/${args.owner}/${args.repo}`)).default_branch;
      const pr = await api.post(`/repos/${args.owner}/${args.repo}/pulls`, { head: args.head, base, title: args.title, body: args.body ?? "" });
      return { number: pr.number, html_url: pr.html_url };
    },
  },
  {
    name: "create_branch_and_commit_files",
    title: "Create branch and commit files",
    description: "Creates a new branch from `base` (or the default branch) and commits one or more file creates/updates/deletes to it in a single atomic commit, via the contents API. For `update` or `delete` operations, fetch the file's current `sha` first with get_file.",
    inputSchema: {
      type: "object",
      additionalProperties: false,
      required: ["owner", "repo", "new_branch", "files", "message"],
      properties: {
        owner: OWNER,
        repo: REPO,
        base: { type: "string", description: "Branch to branch from; defaults to the repo default branch" },
        new_branch: { type: "string", minLength: 1 },
        message: { type: "string", minLength: 1 },
        files: {
          type: "array",
          minItems: 1,
          items: {
            type: "object",
            additionalProperties: false,
            required: ["path", "operation"],
            properties: {
              path: { type: "string" },
              operation: { type: "string", enum: ["create", "update", "delete"] },
              content: { type: "string", description: "New file content as plain text (required for create/update)" },
              sha: { type: "string", description: "Current file SHA (required for update/delete)" },
            },
          },
        },
      },
    },
    annotations: writes,
    async handler(api, args) {
      for (const f of args.files) {
        if (f.operation !== "delete" && f.content === undefined) throw new ToolError(`File ${f.path}: content is required for ${f.operation}.`);
        if (f.operation !== "create" && !f.sha) throw new ToolError(`File ${f.path}: sha is required for ${f.operation}.`);
      }
      const base = args.base || (await api.get(`/repos/${args.owner}/${args.repo}`)).default_branch;
      const result = await api.post(`/repos/${args.owner}/${args.repo}/contents`, {
        branch: base,
        new_branch: args.new_branch,
        message: args.message,
        files: args.files.map((f) => ({ operation: f.operation, path: f.path, sha: f.sha, content: f.operation === "delete" ? undefined : b64(f.content) })),
      });
      return { branch: args.new_branch, commit: result.commit?.sha || result?.sha };
    },
  },
  {
    name: "merge_pull_request",
    title: "Merge pull request",
    description: "Merges a pull request. `strategy` matches the repo's allowed merge styles (merge, rebase, rebase-merge, squash, fast-forward-only).",
    inputSchema: {
      type: "object",
      additionalProperties: false,
      required: ["owner", "repo", "index"],
      properties: { owner: OWNER, repo: REPO, index: INDEX, strategy: { type: "string", enum: ["merge", "rebase", "rebase-merge", "squash", "fast-forward-only"], default: "merge" }, delete_branch_after_merge: { type: "boolean", default: false } },
    },
    annotations: destructive,
    async handler(api, args) {
      await api.post(`/repos/${args.owner}/${args.repo}/pulls/${args.index}/merge`, { Do: args.strategy ?? "merge", delete_branch_after_merge: !!args.delete_branch_after_merge });
      return { merged: true, number: args.index };
    },
  },
  {
    name: "import_from_github",
    title: "Import repo from GitHub",
    description: "Imports (migrates) a GitHub repo into Rithub under the caller's account, including issues/PRs/wiki/releases where possible. `github_token` is required for private repos and strongly recommended even for public ones: without it, GitHub's anonymous rate limit (60 requests/hour, shared across every caller on this server's IP) can be already used up by other imports, which surfaces as a plain 500 with no detail. Rithub does the clone synchronously before answering, so this can take from seconds to several minutes depending on repo size -- raise your MCP client's per-call timeout for this tool, or if your client times out anyway, the import is still running server-side; call list_repos afterward to check. A repo that lands but has a few comments skipped (because they belonged to an already-deleted GitHub issue or PR) is reported as imported with a note, not as a failure.",
    inputSchema: {
      type: "object",
      additionalProperties: false,
      required: ["github_full_name"],
      properties: {
        github_full_name: { type: "string", description: "owner/repo on GitHub" },
        repo_owner: { type: "string", description: "Rithub owner to create the repo under; defaults to the caller" },
        repo_name: { type: "string", description: "Name on Rithub; defaults to the GitHub repo name" },
        github_token: { type: "string", description: "GitHub token for private repos; omit for public repos" },
        private: { type: "boolean", default: false },
        mirror: { type: "boolean", default: false, description: "Keep syncing from GitHub afterward" },
      },
    },
    annotations: writes,
    async handler(api, args) {
      const [ghOwner, ghRepo] = args.github_full_name.split("/");
      if (!ghOwner || !ghRepo) throw new ToolError("github_full_name must be `owner/repo`.");
      const repoName = args.repo_name || ghRepo;
      const repoOwner = args.repo_owner || (await api.get("/user")).login;
      const body = {
        clone_addr: `https://github.com/${ghOwner}/${ghRepo}.git`,
        repo_name: repoName,
        repo_owner: repoOwner,
        service: "github",
        mirror: !!args.mirror,
        private: !!args.private,
        wiki: true,
        issues: true,
        pull_requests: true,
        releases: true,
        labels: true,
        milestones: true,
      };
      if (args.github_token) body.auth_token = args.github_token;
      try {
        const repo = await api.post("/repos/migrate", body);
        return { imported: true, full_name: repo.full_name, html_url: repo.html_url };
      } catch (err) {
        const message = typeof err.body === "string" ? err.body : err.body?.message || err.message;
        if (message && message.includes("comment references non existent IssueIndex")) {
          // Same recovery as apps/gitea/scripts/lib/bulk-migrate.sh: the repo
          // and its code/issues/PRs land before the comment-import phase can
          // 500 on an orphaned comment, so check whether it's really there.
          const check = await api.get(`/repos/${repoOwner}/${repoName}`).catch(() => null);
          if (check && check.empty === false) {
            return { imported: true, full_name: check.full_name, html_url: check.html_url, note: "Code and most issues/PRs imported; a few comments on an already-deleted GitHub issue or PR were skipped." };
          }
        }
        throw new ToolError(`Import failed: ${message}`);
      }
    },
  },
  {
    name: "list_notifications",
    title: "List notifications",
    description: "Lists the caller's own notification inbox on the engine behind Rithub: new PRs/issues, review requests, mentions, assignment, and status/CI updates on repos the caller watches or participates in. Pass `owner`+`repo` to scope to one repo; omit both for the caller's whole inbox across every repo. `status_types` filters by read state (defaults to unread only); pass `all: true` to include read ones regardless. Each entry has `updated_at` so an agent can tell how fresh it is.",
    inputSchema: {
      type: "object",
      additionalProperties: false,
      properties: {
        owner: OWNER,
        repo: REPO,
        all: { type: "boolean", default: false, description: "Include already-read notifications too" },
        status_types: { type: "array", items: { type: "string", enum: ["unread", "read", "pinned"] }, description: "Defaults to [\"unread\"]" },
        subject_type: { type: "array", items: { type: "string", enum: ["issue", "pull", "commit", "repository"] } },
        since: { type: "string", description: "RFC3339 timestamp; only notifications updated at or after this time" },
        before: { type: "string", description: "RFC3339 timestamp; only notifications updated at or before this time" },
        limit: { type: "integer", minimum: 1, maximum: 50, default: 20 },
      },
    },
    annotations: readOnly,
    async handler(api, args) {
      if ((args.owner && !args.repo) || (!args.owner && args.repo)) throw new ToolError("Pass both owner and repo to scope to one repo, or neither for the whole inbox.");
      const query = {
        all: args.all ? "true" : undefined,
        "status-types": args.status_types?.length ? args.status_types.join(",") : undefined,
        "subject-type": args.subject_type?.length ? args.subject_type.join(",") : undefined,
        since: args.since,
        before: args.before,
        limit: String(args.limit ?? 20),
      };
      const path = args.owner ? `/repos/${args.owner}/${args.repo}/notifications` : "/notifications";
      const threads = await api.get(path, { query });
      return {
        notifications: (threads || []).map((t) => ({
          id: t.id,
          unread: t.unread,
          pinned: t.pinned,
          updated_at: t.updated_at,
          repository: t.repository?.full_name,
          subject: { type: t.subject?.type, title: t.subject?.title, state: t.subject?.state, html_url: t.subject?.html_url ?? t.subject?.url, latest_comment_url: t.subject?.latest_comment_html_url },
        })),
      };
    },
  },
  {
    name: "mark_read",
    title: "Mark notification(s) read",
    description: "Marks one notification thread (by `id`, from list_notifications) as read, or marks all matching notifications read when `id` is omitted (optionally scoped to `owner`+`repo`, and to `all: true` to also re-mark already-read ones). `to_status` can instead mark unread or pinned.",
    inputSchema: {
      type: "object",
      additionalProperties: false,
      properties: {
        id: { type: "integer", minimum: 1, description: "Notification thread id; omit to mark every matching notification" },
        owner: OWNER,
        repo: REPO,
        all: { type: "boolean", default: false, description: "Only used when id is omitted: also re-mark already-read notifications" },
        to_status: { type: "string", enum: ["unread", "read", "pinned"], default: "read" },
      },
    },
    annotations: writes,
    async handler(api, args) {
      if ((args.owner && !args.repo) || (!args.owner && args.repo)) throw new ToolError("Pass both owner and repo to scope to one repo, or neither.");
      const toStatus = args.to_status ?? "read";
      if (args.id) {
        const thread = await api.patch(`/notifications/threads/${args.id}`, undefined, { query: { "to-status": toStatus } });
        return { id: args.id, unread: thread?.unread ?? toStatus === "unread", pinned: thread?.pinned ?? toStatus === "pinned" };
      }
      const query = { all: args.all ? "true" : undefined, "to-status": toStatus };
      const path = args.owner ? `/repos/${args.owner}/${args.repo}/notifications` : "/notifications";
      await api.put(path, undefined, { query });
      return { marked: toStatus, scope: args.owner ? `${args.owner}/${args.repo}` : "all" };
    },
  },
  {
    name: "mint_agent_token",
    title: "Mint agent-scoped token",
    description: "Mints a new access token limited to ONE repo and a chosen scope, for handing to an agent instead of your full account token. `read` = view only. `pr` = view + open branches/commits/pull requests/issues/comments, never merge or change settings. `full` = everything in that one repo except deleting/transferring it or changing its settings. Requires push access to the repo. The token is returned once in this response -- store it then, it cannot be shown again.",
    inputSchema: {
      type: "object",
      additionalProperties: false,
      required: ["owner", "repo", "scope"],
      properties: {
        owner: OWNER,
        repo: REPO,
        scope: { type: "string", enum: SCOPES, description: "read | pr | full -- see tool description." },
        ttl_hours: { type: "integer", minimum: 1, maximum: 24 * 90, default: 24 * 7 },
        label: { type: "string", description: "A note to remember what this token is for" },
      },
    },
    annotations: writes,
    ownerOnly: true,
    async handler(api, args, ctx) {
      try {
        const result = await mintAgentToken(api, ctx.token, { owner: args.owner, repo: args.repo, scope: args.scope, ttlHours: args.ttl_hours, label: args.label });
        return { ...result, note: "Store this token now -- it will not be shown again." };
      } catch (err) {
        return unwrapActionError(err);
      }
    },
  },
  {
    name: "list_agent_tokens",
    title: "List agent-scoped tokens",
    description: "Lists active (non-revoked, non-expired) agent-scoped tokens minted for one repo. Never returns a raw token value, only metadata. Requires push access to the repo.",
    inputSchema: { type: "object", additionalProperties: false, required: ["owner", "repo"], properties: { owner: OWNER, repo: REPO } },
    annotations: readOnly,
    ownerOnly: true,
    async handler(api, args) {
      try {
        return { tokens: await listAgentTokens(api, { owner: args.owner, repo: args.repo }) };
      } catch (err) {
        return unwrapActionError(err);
      }
    },
  },
  {
    name: "revoke_agent_token",
    title: "Revoke agent-scoped token",
    description: "Revokes one agent-scoped token by its id (from mint_agent_token or list_agent_tokens). Takes effect immediately -- the next request using it is rejected. Only the login that minted a token may revoke it.",
    inputSchema: { type: "object", additionalProperties: false, required: ["id"], properties: { id: { type: "string", minLength: 1 } } },
    annotations: destructive,
    ownerOnly: true,
    async handler(api, args) {
      try {
        return await revokeAgentToken(api, { id: args.id });
      } catch (err) {
        return unwrapActionError(err);
      }
    },
  },
  {
    name: "enable_agent_on_repo",
    title: "Enable the agent PR loop on a repo",
    description: "Turns on the agent PR loop for one repo: labelling any open issue \"agent\" (the label is created automatically if it doesn't exist yet) makes a server-side agent read the issue, propose a real fix, commit it on a new branch, and open a pull request that links the issue -- commenting on the issue when it starts and when it finishes. Internally mints a pr-scope (or full-scope) agent token bound to this repo, so the agent can never touch any other repo and, at pr scope, can never merge or change settings itself. Requires push access to the repo.",
    inputSchema: {
      type: "object",
      additionalProperties: false,
      required: ["owner", "repo"],
      properties: { owner: OWNER, repo: REPO, scope: { type: "string", enum: ["pr", "full"], default: "pr" } },
    },
    annotations: writes,
    ownerOnly: true,
    async handler(api, args, ctx) {
      try {
        return await enableAgentOnRepo(api, ctx.token, { owner: args.owner, repo: args.repo, scope: args.scope });
      } catch (err) {
        return unwrapActionError(err);
      }
    },
  },
  {
    name: "disable_agent_on_repo",
    title: "Disable the agent PR loop on a repo",
    description: "Turns off the agent PR loop for one repo by revoking its internal agent token; new \"agent\" labels stop triggering anything. Requires push access to the repo.",
    inputSchema: { type: "object", additionalProperties: false, required: ["owner", "repo"], properties: { owner: OWNER, repo: REPO } },
    annotations: destructive,
    ownerOnly: true,
    async handler(api, args) {
      try {
        return await disableAgentOnRepo(api, { owner: args.owner, repo: args.repo });
      } catch (err) {
        return unwrapActionError(err);
      }
    },
  },
];
