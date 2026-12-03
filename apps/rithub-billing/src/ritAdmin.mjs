// Resolves a Rithub login from a paying customer's email, read-only, so Pro
// can turn on the moment the Dodo webhook fires instead of only on
// rithub-lifecycle's 15-minute poll (RIT-MON instant-grant pass, 2026-12-03).
//
// Same admin API + token rithub-lifecycle.py already uses (GET
// /api/v1/admin/users, paginated, matched by email -- the engine has no
// server-side "search by email" filter, only login_name/source_id). No new
// token minted: reuses the read-only admin token already minted for
// rithub-mcp (see rithub-lifecycle.py's own documented fallback), read from
// /etc/products/rithub-mcp.env the same way.
//
// Fails closed everywhere: any missing token, network error, timeout, or
// no-match returns null, never throws. A lookup miss here is never a
// permanent miss -- the existing 15-min lifecycle pass still recomputes
// pro-users.json from entitlements.json on its own schedule regardless, so
// this module can only make a grant land sooner, never block it.

import fs from "node:fs";

const DEFAULT_API_BASE = "http://127.0.0.1:3350";
const DEFAULT_MCP_ENV_FILE = "/etc/products/rithub-mcp.env";
const PAGE_LIMIT = 50;
const MAX_PAGES = 20; // 1000 users -- well above this instance's real user count; never loop forever against a misbehaving API.

function loadEnvFile(path) {
  try {
    const out = {};
    for (const line of fs.readFileSync(path, "utf8").split("\n")) {
      const match = /^([A-Z0-9_]+)=(.*)$/.exec(line.trim());
      if (match) out[match[1]] = match[2];
    }
    return out;
  } catch {
    return {};
  }
}

function adminToken() {
  if (process.env.RITHUB_ADMIN_TOKEN) return process.env.RITHUB_ADMIN_TOKEN;
  const mcpEnvFile = process.env.RITHUB_MCP_ENV_FILE || DEFAULT_MCP_ENV_FILE;
  return loadEnvFile(mcpEnvFile).RITHUB_ADMIN_TOKEN || "";
}

function apiBase() {
  return process.env.RITHUB_API_BASE || DEFAULT_API_BASE;
}

/**
 * @param {string} email
 * @param {{timeoutMs?: number, fetchImpl?: typeof fetch}} [opts] fetchImpl is
 *   test-only (inject a fake fetch instead of hitting the real API).
 * @returns {Promise<string|null>} the matching login, or null.
 */
export async function findLoginByEmail(email, { timeoutMs = 4000, fetchImpl = fetch } = {}) {
  const token = adminToken();
  const target = (email || "").trim().toLowerCase();
  if (!token || !target) return null;
  const base = apiBase();
  try {
    for (let page = 1; page <= MAX_PAGES; page += 1) {
      const res = await fetchImpl(`${base}/api/v1/admin/users?limit=${PAGE_LIMIT}&page=${page}`, {
        headers: { Authorization: `token ${token}`, Accept: "application/json" },
        signal: AbortSignal.timeout(timeoutMs),
      });
      if (!res.ok) return null;
      const batch = await res.json();
      if (!Array.isArray(batch) || batch.length === 0) return null;
      for (const user of batch) {
        if ((user?.email || "").trim().toLowerCase() === target) {
          return user.login || null;
        }
      }
      if (batch.length < PAGE_LIMIT) return null;
    }
    return null;
  } catch {
    return null;
  }
}
