import { test } from "node:test";
import assert from "node:assert/strict";

import { TOOLS, ToolError } from "../src/tools.mjs";

test("every tool has a unique name, a JSON schema, and a readOnly/destructive annotation", () => {
  const names = new Set();
  for (const tool of TOOLS) {
    assert.equal(typeof tool.name, "string");
    assert.ok(!names.has(tool.name), `duplicate tool name ${tool.name}`);
    names.add(tool.name);
    assert.equal(tool.inputSchema.type, "object");
    assert.ok("readOnlyHint" in tool.annotations, `${tool.name} missing readOnlyHint`);
    assert.ok("destructiveHint" in tool.annotations, `${tool.name} missing destructiveHint`);
    assert.equal(typeof tool.handler, "function");
  }
  assert.ok(names.has("list_repos"));
  assert.ok(names.has("create_branch_and_commit_files"));
  assert.ok(names.has("merge_pull_request"));
  assert.ok(names.has("import_from_github"));
});

test("merge_pull_request is marked destructive, list_repos is read-only", () => {
  const merge = TOOLS.find((t) => t.name === "merge_pull_request");
  const list = TOOLS.find((t) => t.name === "list_repos");
  assert.equal(merge.annotations.destructiveHint, true);
  assert.equal(list.annotations.readOnlyHint, true);
});

test("the 5 agent-token-management tools exist and are all marked ownerOnly", () => {
  const names = ["mint_agent_token", "list_agent_tokens", "revoke_agent_token", "enable_agent_on_repo", "disable_agent_on_repo"];
  for (const name of names) {
    const tool = TOOLS.find((t) => t.name === name);
    assert.ok(tool, `missing tool ${name}`);
    assert.equal(tool.ownerOnly, true, `${name} should be ownerOnly`);
  }
});

test("mint_agent_token's scope enum matches the 3 real scopes", () => {
  const tool = TOOLS.find((t) => t.name === "mint_agent_token");
  assert.deepEqual(tool.inputSchema.properties.scope.enum, ["read", "pr", "full"]);
});

test("RIT-14: list_notifications and mark_read exist, with the right read/write annotations and no ownerOnly gate", () => {
  const list = TOOLS.find((t) => t.name === "list_notifications");
  const mark = TOOLS.find((t) => t.name === "mark_read");
  assert.ok(list, "missing list_notifications");
  assert.ok(mark, "missing mark_read");
  assert.equal(list.annotations.readOnlyHint, true);
  assert.equal(mark.annotations.readOnlyHint, false);
  assert.ok(!list.ownerOnly);
  assert.ok(!mark.ownerOnly);
});

test("list_notifications rejects owner without repo (and vice versa) before calling the API", async () => {
  const list = TOOLS.find((t) => t.name === "list_notifications");
  await assert.rejects(() => list.handler({}, { owner: "alice" }), ToolError);
  await assert.rejects(() => list.handler({}, { repo: "demo" }), ToolError);
});

test("list_notifications proxies GET /notifications (global) or the repo-scoped path, mapping the thread shape", async () => {
  const list = TOOLS.find((t) => t.name === "list_notifications");
  let seenPath, seenQuery;
  const fakeApi = { get: async (path, opts) => { seenPath = path; seenQuery = opts?.query; return [{ id: 9, unread: true, pinned: false, updated_at: "2026-12-08T00:00:00Z", repository: { full_name: "alice/demo" }, subject: { type: "pull", title: "Fix", state: "open", html_url: "u" } }]; } };
  const result = await list.handler(fakeApi, {});
  assert.equal(seenPath, "/notifications");
  assert.equal(seenQuery["status-types"], undefined);
  assert.equal(result.notifications[0].id, 9);
  assert.equal(result.notifications[0].repository, "alice/demo");
  assert.equal(result.notifications[0].subject.title, "Fix");

  const resultScoped = await list.handler(fakeApi, { owner: "alice", repo: "demo", status_types: ["unread"] });
  assert.equal(seenPath, "/repos/alice/demo/notifications");
  assert.equal(seenQuery["status-types"], "unread");
  assert.ok(resultScoped.notifications.length >= 0);
});

test("mark_read marks one thread by id via PATCH .../threads/{id}, or all via PUT when id is omitted", async () => {
  const mark = TOOLS.find((t) => t.name === "mark_read");
  let patched = null;
  let put = null;
  const fakeApi = {
    patch: async (path, _json, opts) => { patched = { path, query: opts?.query }; return { unread: false, pinned: false }; },
    put: async (path, _json, opts) => { put = { path, query: opts?.query }; },
  };
  const one = await mark.handler(fakeApi, { id: 9 });
  assert.equal(patched.path, "/notifications/threads/9");
  assert.equal(patched.query["to-status"], "read");
  assert.equal(one.id, 9);

  await mark.handler(fakeApi, { owner: "alice", repo: "demo" });
  assert.equal(put.path, "/repos/alice/demo/notifications");
  assert.equal(put.query["to-status"], "read");
});
