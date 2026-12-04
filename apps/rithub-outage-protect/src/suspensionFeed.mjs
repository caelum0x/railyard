// RIT-OPS/RIT-POS: live GitHub-suspension community signal (plans/
// railyard.md "IDEAS 2026-12-04" idea 9, score 1.56, "github mass
// suspended accounts today"). Explicitly a PRODUCT FEATURE, not an
// outbound campaign -- the owner's standing rule stopped ALL outbound
// social posting; this reads a real public source and DISPLAYS it on
// rithub.dev, it never posts anywhere.
//
// githubstatus.com (githubStatusCache.mjs, sibling file) tracks GitHub's
// own infrastructure incidents -- it has nothing to say about a mass
// account-suspension wave, which is a moderation/policy action, not an
// outage. The real, honest, LIVE signal for that is what people are
// actually posting about it in public right now. Checked which public
// search API is actually reachable, unauthenticated, from this box
// before picking one: Reddit's own `old.reddit.com/.../search.json`
// returned an HTML bot-check page, not JSON, when tried live
// (2026-12-04) -- not usable without real API credentials this service
// doesn't have. Hacker News' Algolia search API
// (`hn.algolia.com/api/v1/search`) answered real JSON with no auth
// needed, so that's the real source here -- narrower coverage than
// Reddit would give, but real and live, not invented.
import { readFileSync, writeFileSync, mkdirSync } from "node:fs";
import { dirname } from "node:path";

const SEARCH_URL = "https://hn.algolia.com/api/v1/search";
// A short, deliberately specific list -- "github suspended"/"github
// banned" alone would also surface unrelated personal-account drama with
// no real signal value; anchoring each query to "account" or "org"
// keeps hits relevant to the real search intent this feature answers.
const QUERIES = ["github account suspended", "github org suspended", "github mass suspension", "github banned no reason"];
const LOOKBACK_DAYS = 30;
const POLL_INTERVAL_MS = Number(process.env.SUSPENSION_FEED_POLL_MS || 15 * 60 * 1000);
const CACHE_FILE = process.env.SUSPENSION_FEED_CACHE_FILE || "/var/lib/rithub-outage-protect/suspension-feed-cache.json";
const MAX_ITEMS_KEPT = 15;

let cache = null;

function loadFromDisk() {
  try {
    cache = JSON.parse(readFileSync(CACHE_FILE, "utf8"));
  } catch {
    cache = null;
  }
}

function saveToDisk() {
  try {
    mkdirSync(dirname(CACHE_FILE), { recursive: true });
    writeFileSync(CACHE_FILE, JSON.stringify(cache), "utf8");
  } catch (err) {
    console.error("suspension-feed: failed to persist to disk:", err?.message || err);
  }
}

async function searchOne(query, sinceUnix) {
  const url = `${SEARCH_URL}?query=${encodeURIComponent(query)}&tags=story&numericFilters=created_at_i%3E${sinceUnix}`;
  const res = await fetch(url, { headers: { "User-Agent": "rithub.dev-suspension-feed/0.1 (+https://rithub.dev/github-status)" } });
  if (!res.ok) throw new Error(`${query} -> HTTP ${res.status}`);
  const body = await res.json();
  return body?.hits || [];
}

async function refresh() {
  try {
    const sinceUnix = Math.floor(Date.now() / 1000) - LOOKBACK_DAYS * 86400;
    const results = await Promise.all(QUERIES.map((q) => searchOne(q, sinceUnix)));
    const seen = new Set();
    const items = [];
    for (const hits of results) {
      for (const hit of hits) {
        if (seen.has(hit.objectID)) continue;
        seen.add(hit.objectID);
        items.push({
          id: hit.objectID,
          title: hit.title || hit.story_title || "(no title)",
          url: hit.url || `https://news.ycombinator.com/item?id=${hit.objectID}`,
          hn_url: `https://news.ycombinator.com/item?id=${hit.objectID}`,
          points: hit.points ?? null,
          num_comments: hit.num_comments ?? null,
          created_at: hit.created_at || null,
        });
      }
    }
    items.sort((a, b) => new Date(b.created_at || 0) - new Date(a.created_at || 0));
    cache = {
      ok: true,
      fetchedAt: new Date().toISOString(),
      source: `https://hn.algolia.com/api/v1/search, ${QUERIES.length} queries, last ${LOOKBACK_DAYS} days, polled every ${Math.round(POLL_INTERVAL_MS / 60000)} min`,
      lookbackDays: LOOKBACK_DAYS,
      items: items.slice(0, MAX_ITEMS_KEPT),
      error: null,
    };
    saveToDisk();
  } catch (err) {
    console.error("suspension-feed: refresh failed:", err?.message || err);
    if (cache) cache = { ...cache, ok: false, error: String(err?.message || err), erroredAt: new Date().toISOString() };
  }
}

export function startSuspensionFeedPoller() {
  loadFromDisk();
  refresh();
  setInterval(refresh, POLL_INTERVAL_MS);
}

export function getSuspensionFeedCache() {
  return cache;
}
