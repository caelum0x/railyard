/**
 * GET /trending/feed.xml
 *
 * Plain Atom feed of Ritgram's real trending posts — the "global/trending
 * feed, if the data supports it" extra named in RIT idea #2 ("IDEAS
 * 2026-12-04 (Jev-ranked) — Ritgram" in plans/railyard.md). The data does
 * support it: `GET /v1/trending/posts` (backend/src/controllers/
 * trendingController.ts) already ranks real posts by a live engagement
 * signal for the `/trending` page's own "today" tab — this feed just
 * serializes that same tier as Atom instead of inventing a separate
 * ranking.
 */

import { NextRequest } from 'next/server'
import { RITGRAM_SITE_URL } from '@/lib/site-config'
import { buildAtomFeed, deriveEntryTitle, type FeedEntryInput } from '@/lib/feedXml'

export const runtime = 'nodejs'

const SITE_HOST = new URL(RITGRAM_SITE_URL).host
const MAX_ENTRIES = 30

interface TrendingPost {
  id: string
  content: string | null
  createdAt: string
  user: { username: string } | null
  repository: { fullName: string } | null
}

interface TrendingPostsResponse {
  success?: boolean
  data?: { posts?: TrendingPost[] }
}

async function fetchTrendingPosts(): Promise<TrendingPost[]> {
  const apiUrl = process.env.NEXT_PUBLIC_API_URL ?? ''
  const url = `${apiUrl}/v1/trending/posts?tier=today&limit=${MAX_ENTRIES}`
  try {
    const res = await fetch(url, { cache: 'no-store' })
    if (!res.ok) return []
    const json = (await res.json()) as TrendingPostsResponse
    return Array.isArray(json.data?.posts) ? (json.data?.posts as TrendingPost[]) : []
  } catch {
    return []
  }
}

function toFeedEntry(post: TrendingPost): FeedEntryInput {
  const content = (post.content ?? '').trim()
  const context = post.repository?.fullName ? ` (${post.repository.fullName})` : ''
  return {
    guid: post.id,
    title: deriveEntryTitle(content, `Trending on Ritgram${context}`),
    link: `${RITGRAM_SITE_URL}/post/${post.id}`,
    published: post.createdAt,
    summary: content.length > 0 ? content : `Trending on Ritgram${context}.`,
    authorName: post.user?.username ? `@${post.user.username}` : undefined,
  }
}

export async function GET(_req: NextRequest) {
  const posts = await fetchTrendingPosts()
  const entries = posts.slice(0, MAX_ENTRIES).map(toFeedEntry)

  const xml = buildAtomFeed({
    host: SITE_HOST,
    feedSlug: 'trending',
    title: 'Trending on Ritgram',
    subtitle: "Today's most active real posts on Ritgram.",
    alternateUrl: `${RITGRAM_SITE_URL}/trending`,
    selfUrl: `${RITGRAM_SITE_URL}/trending/feed.xml`,
    entries,
  })

  return new Response(xml, {
    headers: {
      'Content-Type': 'application/atom+xml; charset=utf-8',
      // Trending ranks move faster than a single user's post history, so
      // this gets a shorter edge cache than the per-user/per-repo feeds.
      'Cache-Control': 'public, max-age=120, s-maxage=300',
    },
  })
}
