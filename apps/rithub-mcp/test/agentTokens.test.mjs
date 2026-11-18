import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

// Each test gets its own throwaway data dir so parallel tests (and the
// module-level key cache) never collide with each other or with a real
// deployed data/ directory.
function freshStore() {
  const dir = mkdtempSync(join(tmpdir(), "rithub-agent-tokens-"));
  process.env.RITHUB_MCP_DATA_DIR = dir;
  process.env.RITHUB_MCP_TOKEN_KEY = "11".repeat(32);
  return dir;
}

test("mintToken returns a usable token once; lookupToken resolves its binding and decrypts the backing token", async () => {
  const dir = freshStore();
  try {
    const mod = await import(`../src/agentTokens.mjs?t=${Date.now()}-1`);
    const minted = await mod.mintToken({
      repoOwner: "alice",
      repoName: "demo",
      scope: "pr",
      ttlHours: 1,
      label: "test",
      backingToken: "real-rithub-token-abc",
      mintedByLogin: "alice",
      purpose: "manual",
    });
    assert.ok(minted.token.startsWith(mod.TOKEN_PREFIX));
    const looked = await mod.lookupToken(minted.token);
    assert.equal(looked.repoOwner, "alice");
    assert.equal(looked.repoName, "demo");
    assert.equal(looked.scope, "pr");
    assert.equal(looked.backingToken, "real-rithub-token-abc");
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("a revoked or expired token no longer resolves", async () => {
  const dir = freshStore();
  try {
    const mod = await import(`../src/agentTokens.mjs?t=${Date.now()}-2`);
    const minted = await mod.mintToken({ repoOwner: "a", repoName: "b", scope: "read", ttlHours: 1, backingToken: "x", mintedByLogin: "a" });
    await mod.revokeToken(minted.id);
    assert.equal(await mod.lookupToken(minted.token), null);

    const minted2 = await mod.mintToken({ repoOwner: "a", repoName: "b", scope: "read", ttlHours: -1, backingToken: "x", mintedByLogin: "a" });
    assert.equal(await mod.lookupToken(minted2.token), null);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("listTokensForRepo never includes the encrypted backing token", async () => {
  const dir = freshStore();
  try {
    const mod = await import(`../src/agentTokens.mjs?t=${Date.now()}-3`);
    await mod.mintToken({ repoOwner: "a", repoName: "b", scope: "full", ttlHours: 1, backingToken: "secret", mintedByLogin: "a", label: "ci" });
    const tokens = await mod.listTokensForRepo("a", "b");
    assert.equal(tokens.length, 1);
    assert.equal(tokens[0].label, "ci");
    assert.ok(!("encBackingToken" in tokens[0]));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("revokeAllForRepo only revokes the matching purpose", async () => {
  const dir = freshStore();
  try {
    const mod = await import(`../src/agentTokens.mjs?t=${Date.now()}-4`);
    await mod.mintToken({ repoOwner: "a", repoName: "b", scope: "pr", ttlHours: 1, backingToken: "x", mintedByLogin: "a", purpose: "manual" });
    await mod.mintToken({ repoOwner: "a", repoName: "b", scope: "pr", ttlHours: 1, backingToken: "x", mintedByLogin: "a", purpose: "assign-to-agent" });
    const result = await mod.revokeAllForRepo("a", "b", { purpose: "assign-to-agent" });
    assert.equal(result.revokedCount, 1);
    const remaining = await mod.listTokensForRepo("a", "b");
    assert.equal(remaining.length, 1);
    assert.equal(remaining[0].purpose, "manual");
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
