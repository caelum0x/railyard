import { test } from "node:test";
import assert from "node:assert/strict";

import { TOOLS } from "../src/tools.mjs";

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
