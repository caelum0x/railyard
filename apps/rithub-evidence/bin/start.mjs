#!/usr/bin/env node
// Rithub PR evidence store (LEADER-RITHUB Horizon-2 "changes" service, v1
// slice -- `plans/LEADER-RITHUB.md` Horizon-1 "Changes v1" line: the
// evidence-panel half shipped 2026-12-03 with no real evidence behind it
// ("diff + commands run + test output" honestly omitted "commands run /
// test output" because no evidence service existed yet). This is that
// service. Served behind Caddy at https://rithub.dev/evidence* (handled
// before the engine's own catch-all reverse_proxy, same pattern as every
// sibling rithub-* pm2 service on this box). Zero npm dependencies --
// plain node:http.
//
// What this holds: an agent or CI run posts real evidence (a command, its
// exit code, how long it took, and its truncated+redacted output) against
// a real commit sha on a real repo, authenticated with the reporter's own
// Rithub token, write-access-checked against that repo (never a stored
// admin credential -- see src/rithubClient.mjs). The Changes v1 panel
// reads it back per-PR and renders it next to the deterministic risk
// flags, always labelled "reported by <token owner>" -- this is evidence
// a human or agent said happened, not independently-verified CI output.
//
// `source` (2026-12-03): records *how* an entry was posted, orthogonal to
// `reported_by` (*who*, already permission-checked). "manual" (default,
// unchanged behavior for every caller that doesn't send it): a human/agent
// ran `rit evidence report` or the one-line curl by hand. "hook": `rit
// evidence hook install`'s git pre-push hook posted it automatically on a
// real `git push`, no human step in between. "actions": a workflow step
// on the engine's own Actions runner posted it with its job token.
import http from "node:http";
import crypto from "node:crypto";

import { ApiError, resolveCallerAndRepoPerms, resolveReadAccess, listPullCommitShas } from "../src/rithubClient.mjs";
import { redactSecrets } from "../src/redact.mjs";
import { appendEvidence, listEvidenceForCommit, listEvidenceForShas } from "../src/store.mjs";
import { allow } from "../src/rateLimit.mjs";

const PORT = Number(process.env.PORT || 3373);
const RITHUB_BASE_URL = (process.env.RITHUB_BASE_URL || "https://rithub.dev").replace(/\/$/, "");
const MAX_OUTPUT_BYTES = Number(process.env.RITHUB_EVIDENCE_MAX_OUTPUT_BYTES || 65536);
const RATE_LIMIT_PER_MIN = Number(process.env.RITHUB_EVIDENCE_RATE_LIMIT_PER_MIN || 30);

const NAME_RE = /^[A-Za-z0-9._-]{1,100}$/;
const SHA_RE = /^[0-9a-f]{7,40}$/i;
const MAX_COMMAND_LEN = 4000;
// Who/what posted this entry, distinct from `reported_by` (the token
// owner, already permission-checked). "manual": a human or agent ran
// `rit evidence report`/the one-line curl by hand (the only shape that
// existed before 2026-12-03, kept as the default so old callers need no
// change). "hook": `rit evidence hook install`'s git pre-push hook ran it
// automatically on a real push, with no human step in between -- see
// packages/rithub-cli/src/evidence.mjs. "actions": a workflow step on the
// engine's own built-in Actions runner posted it using its job token (see
// apps/rithub-evidence/README.md's Actions snippet) -- not yet proven
// live anywhere in this portfolio, accepted here so the day it is, no
// server change is needed.
const ALLOWED_SOURCES = new Set(["manual", "hook", "actions"]);
const MAX_RAW_BODY_BYTES = 2_000_000; // generous pre-truncation cap; real stored output is capped far lower above

function sendJson(res, status, body) {
  const payload = JSON.stringify(body);
  res.writeHead(status, { "Content-Type": "application/json; charset=utf-8", "Content-Length": Buffer.byteLength(payload) });
  res.end(payload);
}

function bearerToken(req) {
  const header = req.headers.authorization || "";
  const match = /^Bearer\s+(.+)$/i.exec(header) || /^token\s+(.+)$/i.exec(header);
  return match ? match[1].trim() : null;
}

function readJsonBody(req) {
  return new Promise((resolve, reject) => {
    const chunks = [];
    let size = 0;
    req.on("data", (c) => {
      size += c.length;
      if (size > MAX_RAW_BODY_BYTES) {
        reject(Object.assign(new Error("body too large"), { statusCode: 413 }));
        req.destroy();
        return;
      }
      chunks.push(c);
    });
    req.on("end", () => {
      const raw = Buffer.concat(chunks).toString("utf8");
      if (!raw) {
        resolve({});
        return;
      }
      try {
        resolve(JSON.parse(raw));
      } catch (err) {
        reject(Object.assign(new Error("invalid JSON body"), { statusCode: 400 }));
      }
    });
    req.on("error", reject);
  });
}

/** Truncates a UTF-8 string to at most `maxBytes` bytes without splitting
 * a multi-byte codepoint in half (re-decodes with `fatal: false`, which
 * drops a trailing partial sequence cleanly). */
function truncateUtf8(text, maxBytes) {
  const buf = Buffer.from(text, "utf8");
  if (buf.length <= maxBytes) return { text, truncated: false };
  const sliced = buf.subarray(0, maxBytes);
  return { text: new TextDecoder("utf-8", { fatal: false }).decode(sliced), truncated: true };
}

async function handlePostEvidence(req, res, owner, repo, sha) {
  const token = bearerToken(req);
  if (!token) {
    sendJson(res, 401, { error: "a bearer token is required (`Authorization: Bearer <rithub token>`)." });
    return;
  }
  let perms;
  try {
    perms = await resolveCallerAndRepoPerms({ baseUrl: RITHUB_BASE_URL, token, owner, repo });
  } catch (err) {
    sendJson(res, 502, { error: `could not reach Rithub to check permissions: ${err.message}` });
    return;
  }
  if (!perms.login) {
    sendJson(res, 401, { error: "that token is not signed in to Rithub." });
    return;
  }
  if (!perms.canPush) {
    sendJson(res, 403, { error: `${perms.login} does not have write access to ${owner}/${repo}.` });
    return;
  }
  if (!allow(`${perms.login}:${owner}/${repo}`, RATE_LIMIT_PER_MIN)) {
    sendJson(res, 429, { error: `rate limit: at most ${RATE_LIMIT_PER_MIN} evidence posts per minute for ${perms.login} on ${owner}/${repo}.` });
    return;
  }

  let body;
  try {
    body = await readJsonBody(req);
  } catch (err) {
    sendJson(res, err.statusCode || 400, { error: err.message });
    return;
  }

  const command = typeof body.command === "string" ? body.command.trim() : "";
  if (!command) {
    sendJson(res, 400, { error: "`command` (string) is required." });
    return;
  }
  const exitCode = Number.isInteger(body.exit_code) ? body.exit_code : null;
  if (exitCode === null) {
    sendJson(res, 400, { error: "`exit_code` (integer) is required." });
    return;
  }
  const durationMs = Number.isFinite(body.duration_ms) && body.duration_ms >= 0 ? Math.round(body.duration_ms) : null;
  if (durationMs === null) {
    sendJson(res, 400, { error: "`duration_ms` (non-negative number) is required." });
    return;
  }
  const rawOutput = typeof body.output === "string" ? body.output : "";
  const source = ALLOWED_SOURCES.has(body.source) ? body.source : "manual";

  // Secrets redacted BEFORE truncation (task scope order: "redact obvious
  // secrets in output before storing") -- truncation only trims length,
  // it must never be the reason an un-redacted secret survives near a cut
  // point, so redact first on the full string, then cap size.
  const { text: redactedOutput, redactedCount } = redactSecrets(rawOutput);
  const { text: storedOutput, truncated } = truncateUtf8(redactedOutput, MAX_OUTPUT_BYTES);

  const entry = {
    id: crypto.randomUUID(),
    owner,
    repo,
    sha,
    command: command.length > MAX_COMMAND_LEN ? `${command.slice(0, MAX_COMMAND_LEN)}…` : command,
    exit_code: exitCode,
    duration_ms: durationMs,
    output: storedOutput,
    output_truncated: truncated,
    output_bytes: Buffer.byteLength(rawOutput, "utf8"),
    redacted_count: redactedCount,
    reported_by: perms.login,
    source,
    created_at: new Date().toISOString(),
  };
  await appendEvidence({ owner, repo, sha, entry });
  sendJson(res, 201, entry);
}

async function handleGetByCommit(req, res, owner, repo, sha) {
  const token = bearerToken(req);
  const cookie = req.headers.cookie;
  const access = await resolveReadAccess({ baseUrl: RITHUB_BASE_URL, token, cookie, owner, repo });
  if (!access.readable) {
    sendJson(res, 404, { error: "not found" }); // never distinguish "private" from "doesn't exist"
    return;
  }
  sendJson(res, 200, { owner, repo, sha, evidence: listEvidenceForCommit({ owner, repo, sha }) });
}

async function handleGetByPull(req, res, owner, repo, number) {
  const token = bearerToken(req);
  const cookie = req.headers.cookie;
  const access = await resolveReadAccess({ baseUrl: RITHUB_BASE_URL, token, cookie, owner, repo });
  if (!access.readable) {
    sendJson(res, 404, { error: "not found" });
    return;
  }
  let shas;
  try {
    shas = await listPullCommitShas({ baseUrl: RITHUB_BASE_URL, token, cookie, owner, repo, number });
  } catch (err) {
    if (err instanceof ApiError && (err.status === 404 || err.status === 403)) {
      sendJson(res, 404, { error: "not found" });
      return;
    }
    sendJson(res, 502, { error: `could not reach Rithub: ${err.message}` });
    return;
  }
  if (!shas) {
    sendJson(res, 404, { error: "not found" });
    return;
  }
  const evidence = listEvidenceForShas({ owner, repo, shas }).slice(0, 20);
  sendJson(res, 200, { owner, repo, number, shas, evidence });
}

const server = http.createServer(async (req, res) => {
  try {
    const url = new URL(req.url, `http://${req.headers.host || "localhost"}`);

    if (req.method === "GET" && url.pathname === "/evidence/health") {
      sendJson(res, 200, { ok: true });
      return;
    }

    const commitMatch = /^\/evidence\/api\/([^/]+)\/([^/]+)\/commits\/([^/]+)$/.exec(url.pathname);
    if (commitMatch) {
      const [, owner, repo, sha] = commitMatch;
      if (!NAME_RE.test(owner) || !NAME_RE.test(repo) || !SHA_RE.test(sha)) {
        sendJson(res, 400, { error: "owner/repo/sha do not look valid." });
        return;
      }
      if (req.method === "POST") {
        await handlePostEvidence(req, res, owner, repo, sha.toLowerCase());
        return;
      }
      if (req.method === "GET") {
        await handleGetByCommit(req, res, owner, repo, sha.toLowerCase());
        return;
      }
    }

    const pullMatch = /^\/evidence\/api\/([^/]+)\/([^/]+)\/pulls\/(\d+)$/.exec(url.pathname);
    if (pullMatch && req.method === "GET") {
      const [, owner, repo, number] = pullMatch;
      if (!NAME_RE.test(owner) || !NAME_RE.test(repo)) {
        sendJson(res, 400, { error: "owner/repo do not look valid." });
        return;
      }
      await handleGetByPull(req, res, owner, repo, Number(number));
      return;
    }

    sendJson(res, 404, { error: "not found" });
  } catch (err) {
    console.error("unhandled error:", err);
    sendJson(res, 500, { error: "internal error" });
  }
});

server.listen(PORT, "127.0.0.1", () => {
  console.log(`rithub-evidence listening on 127.0.0.1:${PORT}`);
});
