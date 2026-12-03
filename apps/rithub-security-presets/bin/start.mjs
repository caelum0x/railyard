#!/usr/bin/env node
// RIT-BRD: vibe-coding security presets (plans/railyard.md "IDEAS
// 2026-12-04", score 2.31). Served behind Caddy at
// https://rithub.dev/security-presets* (apps/rithub-server/custom/
// templates/custom/header.tmpl's client-side script is the only other
// caller of GET /security-presets/status -- same same-origin, no-CORS,
// "fails silently if this sidecar is down" shape as /limits/status).
//
//   POST /security-presets/apply   { owner, repo, token }  -- sniffs
//     package.json, matches a preset, applies its branch protection via
//     the engine's own REST API, runs the preset's grep checks, stores
//     the result. Called fire-and-forget by apps/rithub-agent-gateway
//     right after an ordinary push lands cleanly (see that app's
//     bin/start.mjs) -- this never blocks or holds a push; it runs AFTER
//     one has already gone through.
//   GET  /security-presets/status?owner=&repo=   -- { applied, preset,
//     label, findings[] } for the repo-page badge script, or
//     { applied: false } if no preset has matched yet.
//   GET  /security-presets/view?owner=&repo=      -- plain-language HTML
//     page listing the findings (what the badge links to).
//   GET  /security-presets/health
import http from "node:http";
import { readFileAtHead, grepAnyAtHead } from "../src/dockerGit.mjs";
import { detectPreset, toBranchProtectionBody } from "../src/presets.mjs";
import { getApplied, setApplied, hasApplied } from "../src/store.mjs";

const PORT = Number(process.env.PORT || 3375);
const RITHUB_BASE_URL = (process.env.RITHUB_BASE_URL || "https://rithub.dev").replace(/\/+$/, "");

function sendJson(res, status, body) {
  const payload = JSON.stringify(body);
  res.writeHead(status, { "content-type": "application/json; charset=utf-8", "content-length": Buffer.byteLength(payload), "cache-control": "no-store" });
  res.end(payload);
}

function readJsonBody(req) {
  return new Promise((resolve, reject) => {
    const chunks = [];
    req.on("data", (c) => chunks.push(c));
    req.on("end", () => {
      try {
        resolve(chunks.length ? JSON.parse(Buffer.concat(chunks).toString("utf8")) : {});
      } catch (err) {
        reject(err);
      }
    });
    req.on("error", reject);
  });
}

async function repoDefaultBranch(owner, repo, token) {
  const res = await fetch(`${RITHUB_BASE_URL}/api/v1/repos/${encodeURIComponent(owner)}/${encodeURIComponent(repo)}`, {
    headers: { authorization: `token ${token}`, "user-agent": "rithub-security-presets/0.1" },
    signal: AbortSignal.timeout(8000),
  });
  if (!res.ok) throw new Error(`repo lookup failed: HTTP ${res.status}`);
  const body = await res.json();
  return body?.default_branch || "main";
}

async function applyBranchProtection(owner, repo, token, body) {
  const res = await fetch(`${RITHUB_BASE_URL}/api/v1/repos/${encodeURIComponent(owner)}/${encodeURIComponent(repo)}/branch_protections`, {
    method: "POST",
    headers: { authorization: `token ${token}`, "content-type": "application/json", "user-agent": "rithub-security-presets/0.1" },
    body: JSON.stringify(body),
    signal: AbortSignal.timeout(8000),
  });
  // 201 created, or an "already exists" response for a repeat apply --
  // confirmed live (2026-12-04) the real engine answers that case with
  // 403 + `{"message":"Branch protection already exist"}`, not 422 as
  // first assumed; 422 is kept too since that's the documented
  // validation-error status for this same endpoint. Either way this is a
  // fine outcome, never thrown into the caller's fire-and-forget request.
  let alreadyExists = false;
  if (res.status === 403) {
    try {
      const body = await res.clone().json();
      alreadyExists = /already exist/i.test(body?.message || "");
    } catch {
      /* not JSON, or already consumed -- treat as a real 403 below */
    }
  }
  return { ok: res.ok || res.status === 422 || alreadyExists, status: res.status };
}

/** The actual apply flow: sniff -> match -> protect -> scan -> store.
 * Idempotent per repo (checked via hasApplied before doing any work) --
 * a repo already carrying a preset is never re-applied by a later push,
 * so branch protection isn't fought over on every commit. */
async function applyPresetFor({ owner, repo, token, branch }) {
  if (hasApplied(owner, repo)) return { applied: true, skipped: "already-applied" };

  const ref = branch || "HEAD";
  const pkgText = await readFileAtHead(owner, repo, "package.json", { ref });
  if (!pkgText) return { applied: false, reason: "no package.json" };

  const preset = detectPreset(pkgText);
  if (!preset) return { applied: false, reason: "no matching preset" };

  const defaultBranch = await repoDefaultBranch(owner, repo, token);
  const protectionBody = toBranchProtectionBody(preset, defaultBranch);
  let protectionResult = null;
  if (protectionBody) {
    try {
      protectionResult = await applyBranchProtection(owner, repo, token, protectionBody);
    } catch (err) {
      protectionResult = { ok: false, error: err.message };
    }
  }

  const findings = [];
  for (const check of preset.checks || []) {
    try {
      const hits = await grepAnyAtHead(owner, repo, check.grepAny || [], { pathHints: check.pathHints || [], ref });
      for (const hit of hits) {
        findings.push({ checkId: check.id, label: check.label, severity: check.severity, plain: check.plain, file: hit.path, line: hit.line });
      }
    } catch (err) {
      findings.push({ checkId: check.id, label: check.label, severity: "unknown", plain: `Could not run this check: ${err.message}`, file: "", line: 0 });
    }
  }

  const record = { presetId: preset.id, label: preset.label, branchProtectionApplied: Boolean(protectionResult?.ok), findings };
  setApplied(owner, repo, record);
  return { applied: true, ...record };
}

function escapeHtml(s) {
  return String(s).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
}

function renderViewPage(owner, repo, record) {
  if (!record) {
    return `<!doctype html><html><head><meta charset="utf-8"><title>Security preset</title></head><body><p>No vibe-coding security preset has matched ${escapeHtml(owner)}/${escapeHtml(repo)} yet.</p></body></html>`;
  }
  const rows = record.findings.length
    ? record.findings
        .map(
          (f) =>
            `<li><strong>${escapeHtml(f.label)}</strong> (${escapeHtml(f.severity)}) -- ${escapeHtml(f.file)}${f.line ? ":" + f.line : ""}<br>${escapeHtml(f.plain)}</li>`
        )
        .join("\n")
    : "<li>No issues found by this preset's checks.</li>";
  return `<!doctype html><html><head><meta charset="utf-8"><title>Security preset -- ${escapeHtml(owner)}/${escapeHtml(repo)}</title></head>
<body style="font-family:-apple-system,BlinkMacSystemFont,sans-serif;max-width:720px;margin:40px auto;color:#1d1d1f">
<h1 style="font-size:20px">${escapeHtml(record.label)} preset</h1>
<p>Applied to ${escapeHtml(owner)}/${escapeHtml(repo)}. Branch protection ${record.branchProtectionApplied ? "is set" : "could not be set"}.</p>
<ul>${rows}</ul>
</body></html>`;
}

const server = http.createServer(async (req, res) => {
  try {
    const url = new URL(req.url, `http://${req.headers.host || "localhost"}`);
    if (url.pathname === "/security-presets/health") {
      sendJson(res, 200, { ok: true });
      return;
    }
    if (req.method === "POST" && url.pathname === "/security-presets/apply") {
      let body;
      try {
        body = await readJsonBody(req);
      } catch {
        sendJson(res, 400, { error: "invalid json" });
        return;
      }
      const { owner, repo, token, branch } = body || {};
      if (!owner || !repo || !token) {
        sendJson(res, 400, { error: "owner, repo and token are required" });
        return;
      }
      try {
        const result = await applyPresetFor({ owner, repo, token, branch });
        sendJson(res, 200, result);
      } catch (err) {
        console.error(`security-presets: apply failed for ${owner}/${repo}:`, err.message);
        sendJson(res, 500, { error: err.message });
      }
      return;
    }
    if (req.method === "GET" && url.pathname === "/security-presets/status") {
      const owner = url.searchParams.get("owner");
      const repo = url.searchParams.get("repo");
      if (!owner || !repo) {
        sendJson(res, 400, { error: "owner and repo query params are required" });
        return;
      }
      const record = getApplied(owner, repo);
      sendJson(res, 200, record ? { applied: true, ...record } : { applied: false });
      return;
    }
    if (req.method === "GET" && url.pathname === "/security-presets/view") {
      const owner = url.searchParams.get("owner");
      const repo = url.searchParams.get("repo");
      if (!owner || !repo) {
        res.writeHead(400, { "content-type": "text/plain" });
        res.end("owner and repo query params are required");
        return;
      }
      const record = getApplied(owner, repo);
      const html = renderViewPage(owner, repo, record);
      res.writeHead(200, { "content-type": "text/html; charset=utf-8" });
      res.end(html);
      return;
    }
    res.writeHead(404, { "content-type": "text/plain" });
    res.end("not found");
  } catch (err) {
    console.error("security-presets: unhandled error:", err);
    if (!res.headersSent) res.writeHead(500, { "content-type": "text/plain" });
    res.end("security-presets: internal error");
  }
});

server.listen(PORT, "127.0.0.1", () => {
  console.log(`rithub-security-presets listening on 127.0.0.1:${PORT}`);
});
