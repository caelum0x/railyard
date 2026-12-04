#!/usr/bin/env node
// Rithub GitHub-outage protection (RIT-ACT). Served behind Caddy at
// https://rithub.dev/protect* (handled before the engine's own catch-all
// reverse_proxy, same pattern as /billing*, /mcp*, /agent-tokens*). Zero
// npm dependencies -- plain node:http, matching rithub-billing/rithub-mcp.

import http from "node:http";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { resolveSignedInLogin, resolveSignedInSession } from "../src/ritSession.mjs";
import { makeAdminClient } from "../src/rithubAdmin.mjs";
import { lookupStoredGithubToken } from "../src/githubToken.mjs";
import { enableProtectionForUser } from "../src/protect.mjs";
import { recordRun, getStatus } from "../src/store.mjs";
import { startGithubStatusPoller, getGithubStatusCache } from "../src/githubStatusCache.mjs";
import { startSuspensionFeedPoller, getSuspensionFeedCache } from "../src/suspensionFeed.mjs";

const __dirname = dirname(fileURLToPath(import.meta.url));
const PAGE_HTML = readFileSync(join(__dirname, "..", "src", "protectPage.html"), "utf8");

const PORT = Number(process.env.PORT || 3355);
const RITHUB_BASE_URL = process.env.RITHUB_BASE_URL || "https://rithub.dev";
const RITHUB_API_BASE = process.env.RITHUB_API_BASE || "http://127.0.0.1:3350";
const ADMIN_TOKEN = process.env.RITHUB_ADMIN_TOKEN || "";

const admin = ADMIN_TOKEN ? makeAdminClient({ baseUrl: RITHUB_API_BASE, adminToken: ADMIN_TOKEN }) : null;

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

// RIT-BRD: PAGE_HTML now carries a few __RITHUB_*__ placeholders so the
// page can show the exact same signed-in header/nav/footer chrome as the
// rest of rithub.dev (username, avatar, a real CSRF token for the sign-out
// form). Pure presentation -- enableProtectionForUser/handleEnable/
// handleStatus below are untouched and still resolve their own login via
// resolveSignedInLogin, same as before this pass.
function renderPage(session) {
  return PAGE_HTML
    .replaceAll("__RITHUB_LOGIN__", escapeHtml(session.login))
    .replaceAll("__RITHUB_AVATAR__", escapeHtml(session.avatarUrl || "/assets/img/avatar_default.png"))
    .replaceAll("__RITHUB_CSRF__", escapeHtml(session.csrfToken || ""));
}

function escapeHtml(value) {
  return String(value).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
}

async function handlePage(req, res) {
  const session = await resolveSignedInSession(req);
  if (!session) {
    res.writeHead(302, { Location: `${RITHUB_BASE_URL}/user/login?redirect_to=/protect` });
    res.end();
    return;
  }
  sendHtml(res, 200, renderPage(session));
}

async function handleEnable(req, res) {
  const login = await resolveSignedInLogin(req);
  if (!login) {
    sendJson(res, 401, { ok: false, error: "not signed in" });
    return;
  }
  if (!admin) {
    sendJson(res, 503, { ok: false, error: "not configured yet" });
    return;
  }

  let body;
  try {
    body = await readJsonBody(req);
  } catch {
    sendJson(res, 400, { ok: false, error: "invalid request body" });
    return;
  }

  const pastedToken = typeof body.githubToken === "string" ? body.githubToken.trim() : "";
  const githubToken = pastedToken || (await lookupStoredGithubToken(login));

  try {
    const result = await enableProtectionForUser({ admin, login, githubToken: githubToken || null });
    recordRun(login, result);
    sendJson(res, 200, { ok: true, usedStoredToken: !pastedToken && Boolean(githubToken), ...result });
  } catch (err) {
    sendJson(res, 502, { ok: false, error: String(err?.message || err) });
  }
}

async function handleStatus(req, res) {
  const login = await resolveSignedInLogin(req);
  if (!login) {
    sendJson(res, 401, { ok: false, error: "not signed in" });
    return;
  }
  const status = getStatus(login);
  sendJson(res, 200, { ok: true, login, lastRun: status || null });
}

function handleHealth(res) {
  sendJson(res, 200, { ok: true, configured: Boolean(admin) });
}

// RIT-SEO: public, unauthenticated -- it's a cached read of GitHub's own
// public status data, served from our own server-side poller
// (githubStatusCache.mjs) so the static /github-status page stops hitting
// githubstatus.com from every visitor's browser on every page load.
function handleGithubStatusCache(res) {
  const data = getGithubStatusCache();
  if (!data) {
    sendJson(res, 503, { ok: false, error: "cache warming up, retry shortly" });
    return;
  }
  res.setHeader?.("Cache-Control", "public, max-age=60");
  sendJson(res, 200, data);
}

// RIT-POS idea 9: public, unauthenticated, same shape as the status
// cache above -- a real HN-sourced community signal for "is anyone
// reporting a GitHub suspension wave right now", not an outbound post.
function handleSuspensionFeed(res) {
  const data = getSuspensionFeedCache();
  if (!data) {
    sendJson(res, 503, { ok: false, error: "cache warming up, retry shortly" });
    return;
  }
  res.setHeader?.("Cache-Control", "public, max-age=300");
  sendJson(res, 200, data);
}

const server = http.createServer(async (req, res) => {
  try {
    const url = new URL(req.url, `http://${req.headers.host || "localhost"}`);
    if (req.method === "GET" && url.pathname === "/protect") {
      await handlePage(req, res);
    } else if (req.method === "POST" && url.pathname === "/protect/enable") {
      await handleEnable(req, res);
    } else if (req.method === "GET" && url.pathname === "/protect/status") {
      await handleStatus(req, res);
    } else if (req.method === "GET" && url.pathname === "/protect/health") {
      handleHealth(res);
    } else if (req.method === "GET" && url.pathname === "/protect/github-status-cache") {
      handleGithubStatusCache(res);
    } else if (req.method === "GET" && url.pathname === "/protect/suspension-feed") {
      handleSuspensionFeed(res);
    } else {
      sendJson(res, 404, { error: "not found" });
    }
  } catch (err) {
    console.error("unhandled error:", err);
    sendJson(res, 500, { error: "internal error" });
  }
});

server.listen(PORT, "127.0.0.1", () => {
  console.log(`rithub-outage-protect listening on 127.0.0.1:${PORT}`);
});

// RIT-SEO: starts polling githubstatus.com on boot, independent of any
// request -- the cache is warm (or warming) whether or not /github-status
// has been visited yet.
startGithubStatusPoller();
startSuspensionFeedPoller();
