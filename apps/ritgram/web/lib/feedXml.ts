/**
 * Plain Atom 1.0 feed serialization (RIT idea #2, Jev score 2.30 — "is
 * there an RSS feed for X" — IDEAS 2026-12-04 (Jev-ranked), Ritgram
 * section in plans/railyard.md).
 *
 * Atom over RSS 2.0 on purpose: Atom's `id` element is a required, author-
 * assigned permanent identifier distinct from `link` (RFC 4287 §4.2.6),
 * which is exactly the "stable GUID that survives a URL change" property
 * this feed needs — RSS 2.0's `<guid>` is optional and many feeds skip it.
 * A tag-URI (RFC 4151, `tag:<host>,<year>:<kind>-<id>`) is used for every
 * entry id: it is permanent by construction (never derived from a URL that
 * could later move) and needs no registry, unlike a UUID scheme.
 *
 * Pure functions only — no fetch, no Next.js imports — so this file can be
 * (and was, before being wired into any route) exercised directly with
 * `tsx` against mock data and its output printed and inspected for valid,
 * well-formed XML before ever touching a real request.
 */

export interface FeedEntryInput {
  /** Stable, URL-independent identifier for this entry (not a GUID string itself — wrapped into a tag URI by `buildAtomFeed`). */
  guid: string
  title: string
  link: string
  /** ISO 8601 timestamp the entry was first published. */
  published: string
  /** ISO 8601 timestamp of the most recent edit; defaults to `published` when omitted. */
  updated?: string
  /** Plain-text (not HTML) body — post content on this platform is plain text, never markup. */
  summary: string
  authorName?: string
}

export interface AtomFeedInput {
  /** Host used to build this feed's own tag-URI namespace, e.g. "ritgram.rithub.dev". */
  host: string
  /** Stable per-feed slug for the tag URI, e.g. "user-caelum0x" or "repo-caelum0x-homeplan". */
  feedSlug: string
  title: string
  subtitle?: string
  /** The canonical human-facing page this feed is "about" (rel="alternate"). */
  alternateUrl: string
  /** This feed document's own URL (rel="self"). */
  selfUrl: string
  authorName?: string
  entries: FeedEntryInput[]
}

const XML_ESCAPES: Record<string, string> = {
  '&': '&amp;',
  '<': '&lt;',
  '>': '&gt;',
  '"': '&quot;',
  "'": '&apos;',
}

/** Escapes text for safe placement inside XML element content or attribute values. */
export function escapeXml(value: string): string {
  return value.replace(/[&<>"']/g, (ch) => XML_ESCAPES[ch] ?? ch)
}

/**
 * Strips control characters XML 1.0 forbids outright (everything below
 * U+0020 except tab/newline/carriage-return) — user-authored post content
 * is free text and has no such guarantee, so a stray control byte must
 * never be allowed to produce invalid XML a strict parser then rejects.
 */
function stripInvalidXmlChars(value: string): string {
  // eslint-disable-next-line no-control-regex
  return value.replace(/[\x00-\x08\x0B\x0C\x0E-\x1F]/g, '')
}

function sanitizeText(value: string): string {
  return escapeXml(stripInvalidXmlChars(value))
}

const MAX_TITLE_LEN = 140

/** First line of the content, trimmed to a feed-reader-friendly length. */
export function deriveEntryTitle(content: string, fallback: string): string {
  const firstLine = content.split('\n').find((line) => line.trim().length > 0)?.trim()
  const base = firstLine && firstLine.length > 0 ? firstLine : fallback
  return base.length > MAX_TITLE_LEN ? `${base.slice(0, MAX_TITLE_LEN - 1)}…` : base
}

function toIsoOrNow(value: string | undefined): string {
  if (!value) return new Date().toISOString()
  const parsed = new Date(value)
  return Number.isNaN(parsed.getTime()) ? new Date().toISOString() : parsed.toISOString()
}

function renderEntry(entry: FeedEntryInput, host: string, feedSlug: string): string {
  const published = toIsoOrNow(entry.published)
  const updated = toIsoOrNow(entry.updated ?? entry.published)
  const tagId = `tag:${host},2026:${feedSlug}-${entry.guid}`
  const authorXml = entry.authorName
    ? `\n    <author>\n      <name>${sanitizeText(entry.authorName)}</name>\n    </author>`
    : ''

  return `  <entry>
    <id>${sanitizeText(tagId)}</id>
    <title type="text">${sanitizeText(entry.title)}</title>
    <link rel="alternate" href="${sanitizeText(entry.link)}"/>
    <published>${published}</published>
    <updated>${updated}</updated>
    <summary type="text">${sanitizeText(entry.summary)}</summary>${authorXml}
  </entry>`
}

/**
 * Builds a complete, well-formed Atom 1.0 document. The feed-level
 * `<updated>` is the newest entry's `updated` (or now, for an empty feed) —
 * per RFC 4287 §4.2.14 this must change whenever the feed's content
 * changes, so deriving it from real entry timestamps (rather than always
 * stamping "now") keeps it honest for a feed reader doing conditional
 * polling.
 */
export function buildAtomFeed(input: AtomFeedInput): string {
  const feedId = `tag:${input.host},2026:${input.feedSlug}`
  const newestEntryUpdated = input.entries.reduce<string | null>((acc, e) => {
    const candidate = toIsoOrNow(e.updated ?? e.published)
    return !acc || candidate > acc ? candidate : acc
  }, null)
  const feedUpdated = newestEntryUpdated ?? new Date().toISOString()
  const subtitleXml = input.subtitle
    ? `\n  <subtitle>${sanitizeText(input.subtitle)}</subtitle>`
    : ''
  const authorXml = input.authorName
    ? `\n  <author>\n    <name>${sanitizeText(input.authorName)}</name>\n  </author>`
    : ''

  const entriesXml = input.entries
    .map((entry) => renderEntry(entry, input.host, input.feedSlug))
    .join('\n')

  return `<?xml version="1.0" encoding="utf-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
  <id>${sanitizeText(feedId)}</id>
  <title type="text">${sanitizeText(input.title)}</title>${subtitleXml}
  <updated>${feedUpdated}</updated>
  <link rel="alternate" type="text/html" href="${sanitizeText(input.alternateUrl)}"/>
  <link rel="self" type="application/atom+xml" href="${sanitizeText(input.selfUrl)}"/>
  <generator uri="https://ritgram.rithub.dev">Ritgram</generator>${authorXml}${entriesXml ? `\n${entriesXml}` : ''}
</feed>
`
}
