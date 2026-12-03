#!/usr/bin/env node
// Rithub code search (plans/railyard.md queue item 12: `rit search code` had a
// CLI command and no server endpoint). Served behind Caddy at
// https://rithub.dev/code-search* (handled before the server's catch-all
// reverse_proxy, same pattern as /limits*). Zero npm dependencies.
//
//   GET /code-search?q=<text>&repo=<owner>/<name>   one repo
//   GET /code-search?q=<text>                        every repo the caller can list (newest first, capped)
//   GET /code-search/health
//
// Access is decided by the Rithub server itself with the caller's own token or
// cookie (src/access.mjs); no index is built, so there is no extra disk use and
// results are always current to the default branch's HEAD.

import http from "node:http";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { callerCredentials, listSearchableRepos, readableRepo } from "../src/access.mjs";
import { grepRepo } from "../src/grep.mjs";

const PORT = Number(process.env.PORT || 3371);
const PAGE_HTML = readFileSync(join(dirname(fileURLToPath(import.meta.url)), "..", "src", "searchPage.html"), "utf8");
const MAX_REPOS = Number(process.env.CODE_SEARCH_MAX_REPOS || 30);
const MAX_TOTAL_HITS = 100;
const CONCURRENCY = 4;
const RATE_PER_MIN = Number(process.env.CODE_SEARCH_RATE_PER_MIN || 30);

const buckets = new Map();
function rateLimited(key) {
  const now = Date.now();
  const b = buckets.get(key) || { tokens: RATE_PER_MIN, at: now };
  b.tokens = Math.min(RATE_PER_MIN, b.tokens + ((now - b.at) / 60000) * RATE_PER_MIN);
  b.at = now;
  if (b.tokens < 1) { buckets.set(key, b); return true; }
  b.tokens -= 1;
  buckets.set(key, b);
  if (buckets.size > 10000) buckets.clear();
  return false;
}

function sendJson(res, status, body) {
  const payload = JSON.stringify(body);
  res.writeHead(status, {
    "Content-Type": "application/json; charset=utf-8",
    "Content-Length": Buffer.byteLength(payload),
    "Cache-Control": "no-store",
  });
  res.end(payload);
}

async function mapLimit(items, limit, fn) {
  const out = new Array(items.length);
  let next = 0;
  await Promise.all(Array.from({ length: Math.min(limit, items.length) }, async () => {
    while (next < items.length) {
      const i = next++;
      out[i] = await fn(items[i]);
    }
  }));
  return out;
}

async function search(req, res, url) {
  const q = (url.searchParams.get("q") || "").trim();
  const repoParam = (url.searchParams.get("repo") || "").trim();
  if (q.length < 2 || q.length > 200) return sendJson(res, 400, { ok: false, error: "invalid_query", message: "q must be 2-200 characters" });

  const creds = callerCredentials(req);
  const who = creds.authorization || creds.cookie || req.headers["x-forwarded-for"] || req.socket.remoteAddress || "anon";
  if (rateLimited(String(who).slice(0, 200))) return sendJson(res, 429, { ok: false, error: "rate_limited", message: `max ${RATE_PER_MIN} searches per minute` });

  const started = Date.now();
  let repos;
  if (repoParam) {
    const [owner, repo, extra] = repoParam.split("/");
    const found = extra === undefined && owner && repo ? await readableRepo(owner, repo, creds) : null;
    // 404 for both "does not exist" and "no access", like the server itself.
    if (!found) return sendJson(res, 404, { ok: false, error: "not_found", message: "repository not found" });
    repos = [found];
  } else {
    try {
      repos = await listSearchableRepos(creds, MAX_REPOS);
    } catch (e) {
      return sendJson(res, 502, { ok: false, error: "upstream", message: e.message });
    }
  }

  const perRepo = await mapLimit(repos, CONCURRENCY, async (r) => {
    try {
      const hits = await grepRepo(r.owner, r.repo, q, { maxHits: repoParam ? 100 : 10 });
      return hits.map((h) => ({ repo: `${r.owner}/${r.repo}`, ...h, url: `https://rithub.dev/${r.owner}/${r.repo}/src/branch/${encodeURIComponent(r.defaultBranch || "main")}/${h.path.split("/").map(encodeURIComponent).join("/")}#L${h.line}` }));
    } catch (e) {
      return [{ repo: `${r.owner}/${r.repo}`, error: e.message }];
    }
  });
  const all = perRepo.flat();
  const errors = all.filter((h) => h.error);
  const hits = all.filter((h) => !h.error).slice(0, MAX_TOTAL_HITS);
  sendJson(res, 200, {
    ok: true,
    query: q,
    reposSearched: repos.length,
    reposCapped: !repoParam && repos.length >= MAX_REPOS,
    tookMs: Date.now() - started,
    hits,
    errors: errors.map((e) => ({ repo: e.repo, error: e.error })),
  });
}

const server = http.createServer(async (req, res) => {
  try {
    const url = new URL(req.url, "http://localhost");
    if (req.method !== "GET") return sendJson(res, 405, { ok: false, error: "method_not_allowed" });
    if (url.pathname === "/code-search/health") return sendJson(res, 200, { ok: true });
    if (url.pathname === "/code-search" || url.pathname === "/code-search/") {
      // Browsers get the search page; the page itself, the CLI and agents ask for JSON.
      const wantsHtml = /text\/html/.test(req.headers.accept || "") && url.searchParams.get("format") !== "json";
      if (wantsHtml) {
        res.writeHead(200, { "Content-Type": "text/html; charset=utf-8", "Cache-Control": "no-cache" });
        return res.end(PAGE_HTML);
      }
      return await search(req, res, url);
    }
    return sendJson(res, 404, { ok: false, error: "not_found" });
  } catch (e) {
    console.error("code-search error", e);
    if (!res.headersSent) sendJson(res, 500, { ok: false, error: "internal", message: "search failed" });
  }
});

server.listen(PORT, "127.0.0.1", () => console.log(`rithub-code-search listening on 127.0.0.1:${PORT}`));
