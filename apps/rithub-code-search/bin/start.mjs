#!/usr/bin/env node
// Rithub code search (plans/railyard.md queue item 12: `rit search code` had a
// CLI command and no server endpoint). Served behind Caddy at
// https://rithub.dev/code-search* (handled before the server's catch-all
// reverse_proxy, same pattern as /limits*). Zero npm dependencies.
//
//   GET /code-search?q=<text>&repo=<owner>/<name>   one repo
//   GET /code-search?q=<text>                        every repo the caller can list (newest first, capped)
//   GET /code-search?q=<words>                        multi-word queries AND across terms (git grep --all-match)
//   GET /code-search?q=<pattern>&regex=1              extended-regex mode, timeout-guarded
//   GET /code-search?q=<text>&lang=ts                 restrict to one language's extensions
//   GET /code-search?q=<text>&page=2&pageSize=20       pagination over the ranked hits
//   GET /code-search/health
//
// Access is decided by the Rithub server itself with the caller's own token or
// cookie (src/access.mjs); no index is built, so there is no extra disk use and
// results are always current to the default branch's HEAD. Ranking is BM25-style
// over the retrieved hits (src/rank.mjs) -- there is no persistent index to rank
// against (box disk ~91%), so results are re-scored per query instead.

import http from "node:http";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { callerCredentials, listSearchableRepos, readableRepo } from "../src/access.mjs";
import { grepRepo, fileCommitAgeSec, langPathspecs } from "../src/grep.mjs";
import { rankHits } from "../src/rank.mjs";

const PORT = Number(process.env.PORT || 3371);
const PAGE_HTML = readFileSync(join(dirname(fileURLToPath(import.meta.url)), "..", "src", "searchPage.html"), "utf8");
const MAX_REPOS = Number(process.env.CODE_SEARCH_MAX_REPOS || 30);
const MAX_TOTAL_HITS = 200; // ranked/paginated server-side; a page is always <= MAX_PAGE_SIZE
const MAX_PAGE_SIZE = 50;
const CONCURRENCY = 4;
const RATE_PER_MIN = Number(process.env.CODE_SEARCH_RATE_PER_MIN || 30);
const REGEX_TIMEOUT_MS = 8000; // regex mode gets a slightly longer, still-bounded timeout guard
const RECENCY_MAX_FILES = 12; // the recent-commit boost only runs when it's this cheap (see fileCommitAgeSec)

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

function parsePositiveInt(raw, { fallback, min, max }) {
  const n = Number.parseInt(raw, 10);
  if (!Number.isFinite(n)) return fallback;
  return Math.min(max, Math.max(min, n));
}

async function search(req, res, url) {
  const q = (url.searchParams.get("q") || "").trim();
  const repoParam = (url.searchParams.get("repo") || "").trim();
  if (q.length < 2 || q.length > 200) return sendJson(res, 400, { ok: false, error: "invalid_query", message: "q must be 2-200 characters" });

  const regexMode = ["1", "true"].includes((url.searchParams.get("regex") || "").toLowerCase());
  const lang = (url.searchParams.get("lang") || "").trim();
  const pathspecs = langPathspecs(lang);
  const page = parsePositiveInt(url.searchParams.get("page"), { fallback: 1, min: 1, max: 1000 });
  const pageSize = parsePositiveInt(url.searchParams.get("pageSize"), { fallback: 20, min: 1, max: MAX_PAGE_SIZE });
  // Multi-word queries AND across terms (git grep --all-match, see grep.mjs);
  // regex mode treats the whole string as one pattern instead of splitting it.
  const terms = regexMode ? [q] : q.split(/\s+/).filter(Boolean);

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

  const grepOpts = {
    maxHits: repoParam ? 100 : 10,
    perFile: repoParam ? 20 : 5,
    regex: regexMode,
    pathspecs,
    timeoutMs: regexMode ? REGEX_TIMEOUT_MS : 6000,
  };
  const perRepo = await mapLimit(repos, CONCURRENCY, async (r) => {
    try {
      const hits = await grepRepo(r.owner, r.repo, terms, grepOpts);
      return hits.map((h) => ({ repo: `${r.owner}/${r.repo}`, ...h, url: `https://rithub.dev/${r.owner}/${r.repo}/src/branch/${encodeURIComponent(r.defaultBranch || "main")}/${h.path.split("/").map(encodeURIComponent).join("/")}#L${h.line}` }));
    } catch (e) {
      return [{ repo: `${r.owner}/${r.repo}`, error: e.message }];
    }
  });
  const all = perRepo.flat();
  const errors = all.filter((h) => h.error);
  const rawHits = all.filter((h) => !h.error).slice(0, MAX_TOTAL_HITS);

  // Recent-commit boost (rank.mjs): only when it's cheap -- a handful of
  // distinct files, one `git log -1` exec per file, bounded concurrency,
  // a short per-call timeout, and any failure just means no boost for that
  // file (never a failed search).
  let commitAgeByFile = new Map();
  const uniqueFiles = [...new Map(rawHits.map((h) => [`${h.repo}\u0000${h.path}`, h])).values()];
  if (uniqueFiles.length > 0 && uniqueFiles.length <= RECENCY_MAX_FILES) {
    const ages = await mapLimit(uniqueFiles, CONCURRENCY, async (h) => {
      const [owner, repo] = h.repo.split("/");
      const age = await fileCommitAgeSec(owner, repo, h.path);
      return [`${h.repo}\u0000${h.path}`, age];
    });
    for (const [key, age] of ages) if (age != null) commitAgeByFile.set(key, age);
  }

  const ranked = rankHits(rawHits, terms, { commitAgeByFile });
  const totalHits = ranked.length;
  const hits = ranked.slice((page - 1) * pageSize, page * pageSize);

  sendJson(res, 200, {
    ok: true,
    query: q,
    lang: lang || null,
    regex: regexMode,
    page,
    pageSize,
    totalHits,
    hasMore: page * pageSize < totalHits,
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
