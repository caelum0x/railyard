// Drop known bots, crawlers, link previewers and prefetches before counting.

const BOT_UA = /bot\b|crawler|spider|crawling|slurp|headless|phantomjs|puppeteer|playwright|selenium|lighthouse|pagespeed|pingdom|uptime|monitor|curl\/|wget\/|python-requests|python-urllib|go-http-client|okhttp|java\/|libwww|httpclient|axios\/|node-fetch|undici|facebookexternalhit|embedly|preview|whatsapp|slackbot|discordbot|telegrambot|vercelbot|google-inspectiontool|bingpreview|yandex|baiduspider|duckduckbot|applebot|petalbot|semrush|ahrefs|mj12bot|dotbot|bytespider|gptbot|claudebot|ccbot|perplexity/i;

/** @returns {null | "bot" | "prefetch"} why the request is dropped, or null to keep it */
export function dropReason(headers) {
  const purpose = `${headers.get("purpose") ?? ""} ${headers.get("sec-purpose") ?? ""} ${headers.get("x-purpose") ?? ""} ${headers.get("x-moz") ?? ""}`.toLowerCase();
  if (/prefetch|preview|prerender/.test(purpose)) return "prefetch";
  const ua = headers.get("user-agent") ?? "";
  if (!ua || ua.length < 12 || BOT_UA.test(ua)) return "bot";
  return null;
}

// REC-562: a real visitor reaches a measured site by its domain name, never
// by its bare IP:port -- a pageview whose own `hostname` is a raw IP (private
// like the 10.8.0.3 tailnet box, or public like the 134.122.173.208 droplet,
// both seen serving a throwaway page on :8099) is our own agent tooling or a
// security-scan probe hitting an internal service, not a real visitor to a
// measured site. Checked against the event's declared hostname, not the
// request's `cf-connecting-ip` -- Cloudflare reports the real requester's
// public IP there regardless of which internal host the tracked page itself
// runs on, so an IP-range filter on that header would not have caught this.
const IPV4 = /^\d{1,3}\.\d{1,3}\.\d{1,3}\.\d{1,3}$/;

/** True when a page's own hostname marks it as internal tooling or a QA/scan placeholder, never a real measured site. */
export function isInternalHostname(hostname) {
  const h = String(hostname ?? "").toLowerCase().trim();
  if (!h) return false;
  if (h === "localhost" || h.endsWith(".local") || h.endsWith(".internal") || h.endsWith(".example.com") || h === "example.com") return true;
  if (IPV4.test(h) && h.split(".").every((o) => Number(o) <= 255)) return true; // any bare IPv4 literal, private or public
  if (h.includes(":") && !h.includes(".")) return true; // bare IPv6 literal, never a real site's hostname
  return false;
}
