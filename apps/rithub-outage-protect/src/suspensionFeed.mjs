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
// One query per relevance term, each directly pairing "github" with the
// one word that actually signals a suspension/ban/flag/lock action --
// matches RELEVANCE_TERMS below one-for-one on purpose, so the query and
// the code-side gate agree on what "relevant" means instead of the query
// string guessing at phrasing ("github account suspended" etc, the prior
// phrasing, missed real hits and still let unrelated ones through, see
// RELEVANCE_TERMS comment).
const QUERIES = ["github suspended", "github banned", "github flagged", "github locked"];
// Live 2026-12-04 proof the query string alone isn't enough: a plain
// Ask-HN support-request thread and an unrelated Launch-HN post both
// matched these queries (Algolia's search ranks by relevance across
// title/url/text, it does not require every query word to appear) --
// neither title has anything to do with a suspension. RELEVANCE_TERMS
// is the real gate: a hit only displays if its TITLE contains "github"
// AND at least one of these words, checked in code after the fetch, not
// trusted to the search ranking.
const RELEVANCE_TERMS = ["suspended", "suspension", "banned", "ban", "flagged", "locked"];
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
  // restrictSearchableAttributes=title: tightens the query itself to only
  // match words that actually appear in the story's title, not its url
  // or body text -- the first, cheapest half of the fix (the live bug
  // above matched on url/text tokens, never on the title at all).
  const url = `${SEARCH_URL}?query=${encodeURIComponent(query)}&tags=story&restrictSearchableAttributes=title&numericFilters=created_at_i%3E${sinceUnix}`;
  const res = await fetch(url, { headers: { "User-Agent": "rithub.dev-suspension-feed/0.1 (+https://rithub.dev/github-status)" } });
  if (!res.ok) throw new Error(`${query} -> HTTP ${res.status}`);
  const body = await res.json();
  return body?.hits || [];
}

/** The real gate: a hit only counts as a genuine suspension-wave signal
 * if its OWN TITLE contains "github" AND at least one relevance term --
 * checked here in code, never left to Algolia's relevance ranking
 * (which matches on url/body text too, and is typo-tolerant/partial --
 * exactly what let the 2 unrelated live hits above through). */
function isRelevantTitle(title) {
  const t = (title || "").toLowerCase();
  if (!t.includes("github")) return false;
  return RELEVANCE_TERMS.some((term) => t.includes(term));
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
        const title = hit.title || hit.story_title || "(no title)";
        if (!isRelevantTitle(title)) continue; // the real gate, see isRelevantTitle
        seen.add(hit.objectID);
        items.push({
          id: hit.objectID,
          title,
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
