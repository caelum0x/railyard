/**
 * GET /<owner>/streak-card
 *
 * Server-rendered, shareable OG-style streak card: a 1200x630 PNG per user
 * showing their REAL contribution streak and stats, sourced from the same
 * two public backend routes the profile page already uses —
 * `GET /v1/users/:username` (display name/avatar) and
 * `GET /v1/users/:username/contributions/stats` (currentStreak/
 * longestStreak/totalContributions, computed in
 * `backend/src/services/contributionService.ts` from the user's actual
 * posts, snippets and webhook-sourced repo activity — never invented).
 *
 * This is the PH-launch shareable artifact: `/[owner]/streak` (the HTML
 * page next to this route) points its `og:image`/Twitter-card metadata at
 * this exact URL, so pasting that page's link into X/LinkedIn unfurls the
 * real card below. This route itself is also a stable, embeddable image
 * URL on its own (same no-login pattern as `/badge/<user>.svg`, shipped
 * 2026-11-27) for anyone who wants to drop it directly into a README.
 *
 * `ImageResponse` (`next/og`, bundles satori + resvg) runs on the Node.js
 * runtime here — verified locally before writing this file by invoking it
 * directly outside of Next with mock data (not assumed from docs); see the
 * comment in `streakCardElement.tsx` for the one real rendering quirk that
 * surfaced doing that (a lone non-zero numeric JSX child reads as "more
 * than one child node" to satori — fixed by always stringifying numbers).
 */

import { ImageResponse } from 'next/og'
import { NextRequest } from 'next/server'
import { API_URL } from '../profileApi'
import { buildStreakCardElement, CARD_WIDTH, CARD_HEIGHT } from './streakCardElement'

export const runtime = 'nodejs'

const FETCH_TIMEOUT_MS = 4000

interface MinimalProfile {
  username: string
  displayName: string
  avatarUrl: string | null
}

interface MinimalStats {
  currentStreak: number
  longestStreak: number
  totalContributions: number
}

/** Best-effort fetch with a timeout; never throws. */
async function safeFetchJson(url: string): Promise<Record<string, unknown> | null> {
  const controller = new AbortController()
  const timeout = setTimeout(() => controller.abort(), FETCH_TIMEOUT_MS)
  try {
    const res = await fetch(url, { signal: controller.signal, cache: 'no-store' })
    if (!res.ok) return null
    return (await res.json()) as Record<string, unknown>
  } catch {
    return null
  } finally {
    clearTimeout(timeout)
  }
}

async function loadProfile(username: string): Promise<MinimalProfile | null> {
  const data = await safeFetchJson(`${API_URL}/v1/users/${encodeURIComponent(username)}`)
  if (!data) return null
  const resolvedUsername = typeof data.username === 'string' ? data.username : username
  const displayName =
    typeof data.displayName === 'string' && data.displayName.trim().length > 0
      ? data.displayName
      : resolvedUsername
  const avatarUrl = typeof data.avatar === 'string' && data.avatar.length > 0 ? data.avatar : null
  return { username: resolvedUsername, displayName, avatarUrl }
}

async function loadStats(username: string): Promise<MinimalStats | null> {
  const data = await safeFetchJson(
    `${API_URL}/v1/users/${encodeURIComponent(username)}/contributions/stats`,
  )
  if (
    !data ||
    typeof data.currentStreak !== 'number' ||
    typeof data.longestStreak !== 'number' ||
    typeof data.totalContributions !== 'number'
  ) {
    return null
  }
  return {
    currentStreak: data.currentStreak,
    longestStreak: data.longestStreak,
    totalContributions: data.totalContributions,
  }
}

function notFoundCardElement(username: string) {
  return buildStreakCardElement({
    profile: { username, displayName: username, avatarUrl: null },
    stats: { currentStreak: 0, longestStreak: 0, totalContributions: 0 },
    siteHost: 'ritgram.rithub.dev',
  })
}

export async function GET(
  _req: NextRequest,
  { params }: { params: { owner: string } },
) {
  const username = decodeURIComponent(params.owner || '').trim()

  if (!username || username.length > 39 || !/^[A-Za-z0-9_-]+$/.test(username)) {
    return new Response('invalid username', { status: 400 })
  }

  const [profile, stats] = await Promise.all([loadProfile(username), loadStats(username)])

  if (!profile) {
    // Unknown handle: still return a real (neutral, zeroed) image rather
    // than a broken-image icon in a social-card preview — same fail-open
    // stance as the existing SVG badge route.
    return new ImageResponse(notFoundCardElement(username), {
      width: CARD_WIDTH,
      height: CARD_HEIGHT,
      status: 404,
      headers: { 'Cache-Control': 'public, max-age=300, s-maxage=600' },
    })
  }

  const element = buildStreakCardElement({
    profile,
    stats: stats ?? { currentStreak: 0, longestStreak: 0, totalContributions: 0 },
    siteHost: 'ritgram.rithub.dev',
  })

  return new ImageResponse(element, {
    width: CARD_WIDTH,
    height: CARD_HEIGHT,
    headers: {
      // Stats move at most once a day; short edge cache keeps a just-shared
      // card from looking stale for long without hammering the backend.
      'Cache-Control': 'public, max-age=1800, s-maxage=3600',
    },
  })
}
