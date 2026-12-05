/**
 * GET /<owner>/feed.xml
 *
 * Plain Atom feed of a user's real posts on Ritgram — RIT idea #2 (Jev
 * score 2.30, "is there an RSS feed for X") from
 * "IDEAS 2026-12-04 (Jev-ranked) — Ritgram" in plans/railyard.md. No
 * login, no Follow action needed, same no-auth pattern as the existing
 * `/badge/<user>.svg` and `/<owner>/streak-card` routes — a feed reader
 * can subscribe to anyone's activity cold.
 *
 * Sourced from the same two public backend calls the profile page itself
 * already makes (`profileApi.ts`'s `fetchProfile`/`fetchUserPosts`, real
 * `GET /v1/users/:username` + `GET /v1/posts?username=:username`) — no new
 * backend route, no invented data.
 */

import { NextRequest } from 'next/server'
import { RITGRAM_SITE_URL } from '@/lib/site-config'
import { buildAtomFeed, deriveEntryTitle, type FeedEntryInput } from '@/lib/feedXml'
import { fetchProfile, fetchUserPosts, type Post } from '../profileApi'

export const runtime = 'nodejs'

const SITE_HOST = new URL(RITGRAM_SITE_URL).host
const MAX_ENTRIES = 30
const MAX_USERNAME_LEN = 39 // matches the handle length cap used elsewhere in this app

function toFeedEntry(post: Post, owner: string): FeedEntryInput {
  const content = (post.content ?? '').trim()
  return {
    guid: post.id,
    title: deriveEntryTitle(content, `@${owner} on Ritgram`),
    link: `${RITGRAM_SITE_URL}/post/${post.id}`,
    published: post.createdAt,
    summary: content.length > 0 ? content : `@${owner} posted on Ritgram.`,
    authorName: post.user?.username ? `@${post.user.username}` : undefined,
  }
}

export async function GET(_req: NextRequest, { params }: { params: { owner: string } }) {
  const username = decodeURIComponent(params.owner || '').trim()

  if (!username || username.length > MAX_USERNAME_LEN || !/^[A-Za-z0-9_-]+$/.test(username)) {
    return new Response('invalid username', { status: 400 })
  }

  const { profile, is404 } = await fetchProfile(username)
  if (is404 || !profile) {
    return new Response('user not found', { status: 404 })
  }

  const posts = await fetchUserPosts(username)
  const entries = posts.slice(0, MAX_ENTRIES).map((post) => toFeedEntry(post, username))

  const xml = buildAtomFeed({
    host: SITE_HOST,
    feedSlug: `user-${username}`,
    title: `@${username} on Ritgram`,
    subtitle: `Posts from @${username}'s activity on Ritgram.`,
    alternateUrl: `${RITGRAM_SITE_URL}/${username}`,
    selfUrl: `${RITGRAM_SITE_URL}/${username}/feed.xml`,
    authorName: `@${username}`,
    entries,
  })

  return new Response(xml, {
    headers: {
      'Content-Type': 'application/atom+xml; charset=utf-8',
      // Posts move at most a few times an hour for most accounts -- a
      // short edge cache keeps feed-reader polling cheap without serving
      // a stale feed for long after a new post.
      'Cache-Control': 'public, max-age=300, s-maxage=600',
    },
  })
}
