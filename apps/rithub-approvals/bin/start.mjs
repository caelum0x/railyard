#!/usr/bin/env node
// Rithub push-approval service (RIT-ACT, plans/railyard.md queue item 3).
// Served behind Caddy at https://rithub.dev/approvals* (handled before the
// engine's own catch-all reverse_proxy, same pattern as /protect*,
// /billing*, /device*). Zero npm dependencies -- plain node:http, matching
// every sibling rithub-* pm2 service on this box.
//
// What this holds: a push made with an agent-session token that is a
// force-push, a branch delete, or a push to a protected branch never
// touches the real branch directly. `rit push`/`rit branch delete` stage
// it here instead (see packages/rithub-cli/src/push-approval.mjs); a named
// human with push/admin on the repo lands it with their OWN token
// (`rit push approve <id>` or this page) or throws it away
// (`rit push deny <id>`). This service stores no credential of its own --
// see src/gitOps.mjs's header comment.
import http from "node:http";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { resolveSignedInSession } from "../src/giteaSession.mjs";
import {
  ApprovalError,
  createPendingApproval,
  confirmPendingPush,
  cancelPendingApproval,
  approvePendingApproval,
  denyPendingApproval,
  getApprovalView,
  listApprovalsFor,
} from "../src/approvals.mjs";

const __dirname = dirname(fileURLToPath(import.meta.url));
const SHELL_HTML = readFileSync(join(__dirname, "..", "src", "shell.html"), "utf8");

const PORT = Number(process.env.PORT || 3361);

function escapeHtml(value) {
  return String(value ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
}

function renderShell({ title, session, content }) {
  return SHELL_HTML.replaceAll("__RITHUB_PAGE_TITLE__", escapeHtml(title))
    .replaceAll("__RITHUB_LOGIN__", escapeHtml(session?.login ?? ""))
    .replaceAll("__RITHUB_AVATAR__", escapeHtml(session?.avatarUrl || "/assets/img/avatar_default.png"))
    .replaceAll("__RITHUB_CSRF__", escapeHtml(session?.csrfToken || ""))
    .replace("__RITHUB_CONTENT__", content);
}

function pageBody(prefillOwner, prefillRepo) {
  return `
<div class="rithub-approvals-intro">
  <h1>Held pushes</h1>
  <p>Agent-session pushes that were a force-push, a branch delete, or a push to a protected branch wait here until a named human with push/admin on the repo approves or denies them. Nothing lands until you decide.</p>
</div>
<div class="ui form" style="display:flex;gap:8px;flex-wrap:wrap;align-items:flex-end;margin-bottom:18px">
  <div class="field"><label>Owner</label><input id="rit-ap-owner" type="text" value="${escapeHtml(prefillOwner)}" placeholder="owner" style="width:140px"></div>
  <div class="field"><label>Repo</label><input id="rit-ap-repo" type="text" value="${escapeHtml(prefillRepo)}" placeholder="repo" style="width:160px"></div>
  <div class="field" style="flex:1;min-width:220px"><label>Your Rithub token (push/admin on this repo)</label><input id="rit-ap-token" type="password" placeholder="paste a token -- never stored, used only for this page's requests" style="width:100%"></div>
  <button id="rit-ap-load" class="ui primary button">Load</button>
</div>
<div id="rit-ap-list"><p class="rithub-approval-empty">Enter owner, repo and a token above, then Load.</p></div>
<script>
(function () {
  function qs(id) { return document.getElementById(id); }
  function esc(s) { return String(s == null ? "" : s).replace(/[&<>"']/g, function (c) { return { "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]; }); }
  function card(a, ctx) {
    var badge = '<span class="rithub-approval-badge status-' + esc(a.status) + '">' + esc(a.status) + '</span>';
    var actions = a.status === 'pending'
      ? '<div class="rithub-approval-actions"><button class="ui button" data-id="' + esc(a.id) + '" data-decision="approve">Approve</button><button class="ui button" data-id="' + esc(a.id) + '" data-decision="deny">Deny</button></div>'
      : (a.decided_by ? '<div class="rithub-approval-meta">decided by ' + esc(a.decided_by) + ' at ' + esc(a.decided_at) + '</div>' : '');
    return '<div class="rithub-approval-card">' +
      '<div class="rithub-approval-head"><span class="rithub-approval-repo">' + esc(a.owner) + '/' + esc(a.repo) + ' -- ' + esc(a.target_ref.replace('refs/heads/', '')) + '</span>' + badge + '</div>' +
      '<div class="rithub-approval-meta">' + esc(a.action) + (a.forced ? ' (force)' : '') + ' &middot; requested by ' + esc(a.requested_by) + (a.session_id ? ' &middot; session <code>' + esc(a.session_id) + '</code>' : '') + ' &middot; <code>' + esc((a.oldrev || '').slice(0, 10)) + '</code> &rarr; <code>' + esc((a.newrev || '').slice(0, 10)) + '</code></div>' +
      (a.reason ? '<div class="rithub-approval-meta">' + esc(a.reason) + '</div>' : '') +
      (a.error ? '<div class="rithub-approval-meta" style="color:var(--color-red)">' + esc(a.error) + '</div>' : '') +
      actions + '</div>';
  }
  async function load() {
    var owner = qs('rit-ap-owner').value.trim(), repo = qs('rit-ap-repo').value.trim(), token = qs('rit-ap-token').value.trim();
    var list = qs('rit-ap-list');
    if (!owner || !repo || !token) { list.innerHTML = '<p class="rithub-approval-empty">Owner, repo and a token are all required.</p>'; return; }
    list.innerHTML = '<p class="rithub-approval-empty">Loading…</p>';
    try {
      var res = await fetch('/approvals/api/list?owner=' + encodeURIComponent(owner) + '&repo=' + encodeURIComponent(repo), { headers: { Authorization: 'Bearer ' + token } });
      var body = await res.json();
      if (!res.ok) { list.innerHTML = '<p class="rithub-approval-empty">' + esc(body.error || ('HTTP ' + res.status)) + '</p>'; return; }
      if (!body.approvals.length) { list.innerHTML = '<p class="rithub-approval-empty">No held pushes for ' + esc(owner) + '/' + esc(repo) + '.</p>'; return; }
      list.innerHTML = body.approvals.map(function (a) { return card(a); }).join('');
      Array.prototype.forEach.call(list.querySelectorAll('button[data-decision]'), function (btn) {
        btn.addEventListener('click', function () { decide(btn.getAttribute('data-id'), btn.getAttribute('data-decision'), token); });
      });
    } catch (err) {
      list.innerHTML = '<p class="rithub-approval-empty">' + esc(String(err)) + '</p>';
    }
  }
  async function decide(id, decision, token) {
    try {
      var res = await fetch('/approvals/api/' + encodeURIComponent(id) + '/' + decision, { method: 'POST', headers: { Authorization: 'Bearer ' + token } });
      var body = await res.json();
      if (!res.ok) { alert(body.error || ('HTTP ' + res.status)); }
      load();
    } catch (err) {
      alert(String(err));
    }
  }
  qs('rit-ap-load').addEventListener('click', load);
  if (qs('rit-ap-owner').value && qs('rit-ap-repo').value) {
    qs('rit-ap-token').addEventListener('keydown', function (e) { if (e.key === 'Enter') load(); });
  }
})();
</script>`;
}

function sendJson(res, status, body) {
  const payload = JSON.stringify(body);
  res.writeHead(status, { "Content-Type": "application/json; charset=utf-8", "Content-Length": Buffer.byteLength(payload) });
  res.end(payload);
}

function sendHtml(res, status, html) {
  res.writeHead(status, { "Content-Type": "text/html; charset=utf-8" });
  res.end(html);
}

function readJsonBody(req) {
  return new Promise((resolve, reject) => {
    const chunks = [];
    let size = 0;
    req.on("data", (c) => {
      size += c.length;
      if (size > 1_000_000) {
        reject(new Error("body too large"));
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
        reject(err);
      }
    });
    req.on("error", reject);
  });
}

function bearerToken(req) {
  const header = req.headers.authorization || "";
  const match = /^Bearer\s+(.+)$/i.exec(header) || /^token\s+(.+)$/i.exec(header);
  return match ? match[1].trim() : null;
}

async function handlePage(req, res, url) {
  const session = await resolveSignedInSession(req);
  if (!session) {
    res.writeHead(302, { Location: `https://rithub.dev/user/login?redirect_to=${encodeURIComponent(url.pathname + url.search)}` });
    res.end();
    return;
  }
  const owner = url.searchParams.get("owner") || "";
  const repo = url.searchParams.get("repo") || "";
  sendHtml(res, 200, renderShell({ title: "Held pushes", session, content: pageBody(owner, repo) }));
}

async function withErrors(res, fn) {
  try {
    await fn();
  } catch (err) {
    if (err instanceof ApprovalError) {
      sendJson(res, err.status, { error: err.message });
      return;
    }
    console.error("unhandled error:", err);
    sendJson(res, 500, { error: "internal error" });
  }
}

const server = http.createServer(async (req, res) => {
  const url = new URL(req.url, `http://${req.headers.host || "localhost"}`);
  const token = bearerToken(req);

  if (req.method === "GET" && url.pathname === "/approvals/health") {
    sendJson(res, 200, { ok: true });
    return;
  }
  if (req.method === "GET" && url.pathname === "/approvals") {
    await handlePage(req, res, url);
    return;
  }
  if (req.method === "GET" && url.pathname === "/approvals/api/list") {
    await withErrors(res, async () => {
      const approvals = await listApprovalsFor({ token, owner: url.searchParams.get("owner"), repo: url.searchParams.get("repo"), status: url.searchParams.get("status") || undefined });
      sendJson(res, 200, { approvals });
    });
    return;
  }
  if (req.method === "POST" && url.pathname === "/approvals/api/create") {
    await withErrors(res, async () => {
      const body = await readJsonBody(req);
      const approval = await createPendingApproval({ token, owner: body.owner, repo: body.repo, action: body.action, branch: body.branch, forced: body.forced, reason: body.reason, sessionId: body.session_id, newrevHint: body.newrev });
      sendJson(res, 201, approval);
    });
    return;
  }
  const idMatch = /^\/approvals\/api\/([^/]+)\/(confirm|cancel|approve|deny)$/.exec(url.pathname);
  if (req.method === "POST" && idMatch) {
    await withErrors(res, async () => {
      const [, id, verb] = idMatch;
      const body = await readJsonBody(req).catch(() => ({}));
      let result;
      if (verb === "confirm") result = await confirmPendingPush({ token, id, newrev: body.newrev });
      else if (verb === "cancel") result = await cancelPendingApproval({ token, id });
      else if (verb === "approve") result = await approvePendingApproval({ token, id });
      else result = await denyPendingApproval({ token, id });
      sendJson(res, 200, result);
    });
    return;
  }
  const getIdMatch = /^\/approvals\/api\/([^/]+)$/.exec(url.pathname);
  if (req.method === "GET" && getIdMatch) {
    await withErrors(res, async () => {
      const approval = await getApprovalView({ token, id: getIdMatch[1] });
      sendJson(res, 200, approval);
    });
    return;
  }

  sendJson(res, 404, { error: "not found" });
});

server.listen(PORT, "127.0.0.1", () => {
  console.log(`rithub-approvals listening on 127.0.0.1:${PORT}`);
});
