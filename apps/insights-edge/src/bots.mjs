// Drop known bots, crawlers, link previewers and prefetches before counting.

const BOT_UA = /bot\b|crawler|spider|crawling|slurp|headless|phantomjs|puppeteer|playwright|selenium|lighthouse|pagespeed|pingdom|uptime|monitor|curl\/|wget\/|python-requests|python-urllib|go-http-client|okhttp|java\/|libwww|httpclient|axios\/|node-fetch|undici|facebookexternalhit|embedly|preview|whatsapp|slackbot|discordbot|telegrambot|vercelbot|google-inspectiontool|bingpreview|yandex|baiduspider|duckduckbot|applebot|petalbot|semrush|ahrefs|mj12bot|dotbot|bytespider|gptbot|claudebot|ccbot|perplexity|chatgpt-user|oai-searchbot|claude-user|claude-web|claude-searchbot|anthropic-ai|meta-externalfetcher|mistralai-user|duckassistbot/i;

/**
 * Parse IGNORE_IPS: comma or space separated IPv4 addresses, IPv4 CIDR ranges
 * and exact IPv6 addresses (the owner's own servers, VPN and office). Bad
 * entries are skipped, never thrown on, so a typo cannot take the collector down.
 * @returns {{ v4: Array<[number, number]>, v6: Set<string> }}
 */
export function parseIgnoreIps(raw) {
  const v4 = [];
  const v6 = new Set();
  for (const part of String(raw ?? "").split(/[\s,]+/)) {
    if (!part) continue;
    if (part.includes(":")) {
      v6.add(part.toLowerCase());
      continue;
    }
    const [addr, bitsRaw] = part.split("/");
    const n = ipv4ToInt(addr);
    const bits = bitsRaw === undefined ? 32 : Number(bitsRaw);
    if (n === null || !Number.isInteger(bits) || bits < 0 || bits > 32) continue;
    const mask = bits === 0 ? 0 : (0xffffffff << (32 - bits)) >>> 0;
    v4.push([(n & mask) >>> 0, mask]);
  }
  return { v4, v6 };
}

function ipv4ToInt(addr) {
  const p = String(addr).split(".");
  if (p.length !== 4) return null;
  let n = 0;
  for (const o of p) {
    if (!/^\d{1,3}$/.test(o) || Number(o) > 255) return null;
    n = n * 256 + Number(o);
  }
  return n >>> 0;
}

/** True when `ip` is one of the parsed IGNORE_IPS entries. */
export function ipIgnored(ip, list) {
  if (!ip || !list) return false;
  if (ip.includes(":")) return list.v6.has(ip.toLowerCase());
  const n = ipv4ToInt(ip);
  if (n === null) return false;
  return list.v4.some(([net, mask]) => ((n & mask) >>> 0) === net);
}

/**
 * @param {Headers} headers
 * @param {{ v4: Array<[number, number]>, v6: Set<string> }} [ignore] parsed IGNORE_IPS
 * @returns {null | "bot" | "prefetch" | "internal"} why the request is dropped, or null to keep it
 */
export function dropReason(headers, ignore) {
  if (ignore && ipIgnored(headers.get("cf-connecting-ip") ?? "", ignore)) return "internal";
  const purpose = `${headers.get("purpose") ?? ""} ${headers.get("sec-purpose") ?? ""} ${headers.get("x-purpose") ?? ""} ${headers.get("x-moz") ?? ""}`.toLowerCase();
  if (/prefetch|preview|prerender/.test(purpose)) return "prefetch";
  const ua = headers.get("user-agent") ?? "";
  if (!ua || ua.length < 12 || BOT_UA.test(ua)) return "bot";
  return null;
}
