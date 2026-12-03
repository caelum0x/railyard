#!/usr/bin/env node
// Rithub push usage + limits (owner correction #3, 2026-12-01: "every limit
// shown in the UI before it is hit"). Served behind Caddy at
// https://rithub.dev/limits* (handled before the engine's own catch-all
// reverse_proxy, same pattern as /protect*/billing*/export*). Zero npm
// dependencies -- plain node:http, matching every other small rithub-*
// service on this box.
//
// This service NEVER blocks or throttles a push -- it only reads and
// displays real numbers (per-account commits today, and the busiest single
// repo's pushes today, vs. the free-tier caps `plans/legal/rithub/
// pricing.html`'s "Built for agent-volume commits" note already publishes;
// Pro accounts show "unlimited"). No automatic account action of any kind
// lives here, matching the owner's standing rule that high commit/push
// volume must never trigger suspension.

import http from "node:http";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { resolveSignedInLogin, resolveSignedInSession } from "../src/ritSession.mjs";
import { getProStatus } from "../src/proStatus.mjs";
import { getPushUsage } from "../src/pushUsage.mjs";

const __dirname = dirname(fileURLToPath(import.meta.url));
const PAGE_HTML = readFileSync(join(__dirname, "..", "src", "limitsPage.html"), "utf8");

const PORT = Number(process.env.PORT || 3369);
const RITHUB_BASE_URL = process.env.RITHUB_BASE_URL || "https://rithub.dev";

// The exact two caps `plans/legal/rithub/pricing.html`'s "Built for
// agent-volume commits" note already publishes ("up to 500 pushes/day per
// repo and 2,000 commits/day per account") -- that note existed with no
// live counter behind it before this service; reusing its own numbers so
// this page can never contradict live public copy. Both are far above the
// real observed ceiling of agent-volume use documented in
// plans/railyard.md ("60-70 commits a day" from a single heavy user) -- a
// legitimate agent fleet should never see the warning line, only a runaway
// loop or a scripted abuse pattern would. Nothing here enforces either
// number by blocking a push; both are display-only until a real
// agent-gateway (Horizon 1, not built yet) exists to enforce them at the
// wire. Env-overridable so a real number can be tuned without a deploy.
const DAILY_COMMIT_CAP = Number(process.env.RITHUB_DAILY_COMMIT_CAP || 2000);
const DAILY_PUSH_CAP_PER_REPO = Number(process.env.RITHUB_DAILY_PUSH_CAP_PER_REPO || 500);
const WINDOW_SECONDS = 86400;

function sendJson(res, status, body) {
  const payload = JSON.stringify(body);
  res.writeHead(status, { "Content-Type": "application/json; charset=utf-8", "Content-Length": Buffer.byteLength(payload) });
  res.end(payload);
}

function sendHtml(res, status, html) {
  res.writeHead(status, { "Content-Type": "text/html; charset=utf-8" });
  res.end(html);
}

function escapeHtml(value) {
  return String(value).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
}

/** @returns {Promise<object>} the one honest usage answer for a login, shared by the page and the banner. */
async function buildUsage(login) {
  const { pro, status } = getProStatus(login);
  const { pushes, commits, busiestRepoName, busiestRepoPushes } = await getPushUsage(login, WINDOW_SECONDS);
  const commitCap = pro ? null : DAILY_COMMIT_CAP;
  const pushCapPerRepo = pro ? null : DAILY_PUSH_CAP_PER_REPO;
  const commitRatio = commitCap ? commits / commitCap : 0;
  const pushRatio = pushCapPerRepo ? busiestRepoPushes / pushCapPerRepo : 0;
  return {
    ok: true,
    login,
    pro,
    planStatus: status,
    windowSeconds: WINDOW_SECONDS,
    pushesToday: pushes,
    commitsToday: commits,
    busiestRepoName,
    busiestRepoPushesToday: busiestRepoPushes,
    commitCap,
    pushCapPerRepo,
    nearCommitCap: Boolean(commitCap) && commitRatio >= 0.8,
    overCommitCap: Boolean(commitCap) && commits >= commitCap,
    nearPushCap: Boolean(pushCapPerRepo) && pushRatio >= 0.8,
    overPushCap: Boolean(pushCapPerRepo) && busiestRepoPushes >= pushCapPerRepo,
  };
}

function renderPage(session, usage) {
  // Embedded directly as a JS object literal (not inside quotes to parse),
  // so no quote-escaping round-trip is needed; only `<` is neutralized to
  // block a `</script>` break-out, standard practice for inline JSON.
  const usageJson = JSON.stringify(usage).replace(/</g, "\\u003c");
  return PAGE_HTML
    .replaceAll("__RITHUB_LOGIN__", escapeHtml(session.login))
    .replaceAll("__RITHUB_AVATAR__", escapeHtml(session.avatarUrl || "/assets/img/avatar_default.png"))
    .replaceAll("__RITHUB_CSRF__", escapeHtml(session.csrfToken || ""))
    .replace("__RITHUB_USAGE_JSON__", usageJson);
}

async function handlePage(req, res) {
  const session = await resolveSignedInSession(req);
  if (!session) {
    res.writeHead(302, { Location: `${RITHUB_BASE_URL}/user/login?redirect_to=/limits` });
    res.end();
    return;
  }
  const usage = await buildUsage(session.login);
  sendHtml(res, 200, renderPage(session, usage));
}

async function handleStatus(req, res) {
  const login = await resolveSignedInLogin(req);
  if (!login) {
    sendJson(res, 401, { ok: false, error: "not signed in" });
    return;
  }
  const usage = await buildUsage(login);
  sendJson(res, 200, usage);
}

function handleHealth(res) {
  sendJson(res, 200, { ok: true });
}

const server = http.createServer(async (req, res) => {
  try {
    const url = new URL(req.url, `http://${req.headers.host || "localhost"}`);
    if (req.method === "GET" && url.pathname === "/limits") {
      await handlePage(req, res);
    } else if (req.method === "GET" && url.pathname === "/limits/status") {
      await handleStatus(req, res);
    } else if (req.method === "GET" && url.pathname === "/limits/health") {
      handleHealth(res);
    } else {
      sendJson(res, 404, { error: "not found" });
    }
  } catch (err) {
    console.error("unhandled error:", err);
    sendJson(res, 500, { error: "internal error" });
  }
});

server.listen(PORT, "127.0.0.1", () => {
  console.log(`rithub-limits listening on 127.0.0.1:${PORT}`);
});
