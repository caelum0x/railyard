// RIT-SEO: server-side cache for GitHub's own public status API.
//
// Polls githubstatus.com on a fixed schedule (default 5 min) instead of
// letting every visitor's browser hit GitHub's API directly on every page
// load -- the static /github-status page now reads this cache via
// GET /protect/github-status-cache (already routed to this pm2 service by
// Caddy's existing /protect* handle block, same pattern as /protect/status
// and /protect/health -- no new Caddy rule needed).
//
// Also computes real monthly downtime-minutes per affected component,
// derived straight from GitHub's own incident timestamps (first update ->
// resolved, or "now" for an incident still open) -- not an estimate or a
// number GitHub itself publishes, so it's labelled as derived on the page.

import { readFileSync, writeFileSync, mkdirSync } from "node:fs";
import { dirname } from "node:path";

const SUMMARY_URL = "https://www.githubstatus.com/api/v2/summary.json";
const INCIDENTS_URL = "https://www.githubstatus.com/api/v2/incidents.json";
const POLL_INTERVAL_MS = Number(process.env.GITHUB_STATUS_POLL_MS || 5 * 60 * 1000);
const CACHE_FILE =
  process.env.GITHUB_STATUS_CACHE_FILE ||
  "/var/lib/rithub-outage-protect/github-status-cache.json";
const MAX_INCIDENTS_KEPT = 20;

let cache = null; // see refresh() for shape

function loadFromDisk() {
  try {
    cache = JSON.parse(readFileSync(CACHE_FILE, "utf8"));
  } catch {
    cache = null; // fresh box or first boot -- /protect/github-status-cache reports 503 until the first refresh() lands.
  }
}

function saveToDisk() {
  try {
    mkdirSync(dirname(CACHE_FILE), { recursive: true });
    writeFileSync(CACHE_FILE, JSON.stringify(cache), "utf8");
  } catch (err) {
    console.error("github-status-cache: failed to persist to disk:", err?.message || err);
  }
}

function minutesBetween(startIso, endIso) {
  if (!startIso) return 0;
  const start = new Date(startIso).getTime();
  const end = new Date(endIso || Date.now()).getTime();
  if (!Number.isFinite(start) || !Number.isFinite(end) || end <= start) return 0;
  return Math.round((end - start) / 60000);
}

// Buckets each incident's real duration into YYYY-MM x component, straight
// from GitHub's own incident.components[] + created_at/resolved_at.
function computeMonthlyDowntime(incidents) {
  const buckets = new Map(); // `${month}::${component}` -> minutes
  for (const inc of incidents || []) {
    const start = inc.created_at;
    if (!start) continue;
    const minutes = minutesBetween(start, inc.resolved_at);
    if (minutes <= 0) continue;
    const month = start.slice(0, 7);
    const names = Array.isArray(inc.components) && inc.components.length
      ? inc.components.map((c) => c.name).filter(Boolean)
      : ["Unspecified"];
    for (const name of names) {
      const key = `${month}::${name}`;
      buckets.set(key, (buckets.get(key) || 0) + minutes);
    }
  }
  return Array.from(buckets.entries())
    .map(([key, minutes]) => {
      const [month, component] = key.split("::");
      return { month, component, minutes };
    })
    .sort((a, b) => (a.month === b.month ? a.component.localeCompare(b.component) : b.month < a.month ? 1 : -1));
}

async function fetchJson(url) {
  const res = await fetch(url, { headers: { "User-Agent": "rithub.dev/github-status-cache (+https://rithub.dev/github-status)" } });
  if (!res.ok) throw new Error(`${url} -> HTTP ${res.status}`);
  return res.json();
}

async function refresh() {
  try {
    const [summary, incidentsPayload] = await Promise.all([fetchJson(SUMMARY_URL), fetchJson(INCIDENTS_URL)]);
    const incidents = incidentsPayload?.incidents || [];
    cache = {
      ok: true,
      fetchedAt: new Date().toISOString(),
      source: "https://www.githubstatus.com/api/v2 (summary.json, incidents.json), polled server-side every " +
        Math.round(POLL_INTERVAL_MS / 60000) + " min",
      status: summary?.status || null,
      components: (summary?.components || []).map((c) => ({ name: c.name, status: c.status })),
      incidents: incidents.slice(0, MAX_INCIDENTS_KEPT).map((inc) => ({
        id: inc.id,
        name: inc.name,
        impact: inc.impact,
        status: inc.status,
        started_at: inc.created_at,
        resolved_at: inc.resolved_at,
        shortlink: inc.shortlink,
        components: (inc.components || []).map((c) => c.name),
        duration_minutes: minutesBetween(inc.created_at, inc.resolved_at),
      })),
      monthlyDowntimeMinutes: computeMonthlyDowntime(incidents),
      error: null,
    };
    saveToDisk();
  } catch (err) {
    console.error("github-status-cache: refresh failed:", err?.message || err);
    // Keep serving the last good cache (clearly marked stale) rather than a hard error.
    if (cache) cache = { ...cache, ok: false, error: String(err?.message || err), erroredAt: new Date().toISOString() };
  }
}

export function startGithubStatusPoller() {
  loadFromDisk();
  refresh();
  setInterval(refresh, POLL_INTERVAL_MS);
}

export function getGithubStatusCache() {
  return cache;
}
