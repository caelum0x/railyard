/**
 * /<owner>/streak — the shareable streak-card page.
 *
 * A real page (not a bare image URL) is the thing a share button hands
 * out: pasting a bare image link into X/LinkedIn doesn't unfurl as a rich
 * card, but pasting THIS page's URL does — `layout.tsx` in this same
 * directory sets `og:image`/Twitter-card to `/[owner]/streak-card` (the
 * real server-rendered PNG next to this file), so the link preview shows
 * the actual card.
 *
 * Async Server Component + `notFound()` before any HTML is sent, same
 * pattern `../page.tsx` already uses for the profile route itself (fixed
 * there 2026-11-17 after a client-only version 200'd for nonexistent
 * usernames) — a plain `curl` or crawler hitting an unknown handle's
 * `/streak` page gets a real 404, not a 200 loading shell.
 */

import { notFound } from 'next/navigation'
import Link from 'next/link'
import { fetchProfile, fetchContributionStats } from '../profileApi'
import { RITGRAM_SITE_URL } from '@/lib/site-config'
import { StreakShareActions } from './StreakShareActions'

interface PageProps {
  params: { owner: string }
}

export default async function StreakSharePage({ params }: PageProps) {
  const { owner: username } = params
  const [{ profile, is404 }, stats] = await Promise.all([
    fetchProfile(username),
    fetchContributionStats(username),
  ])

  if (is404) notFound()

  const displayName = profile?.displayName || username
  const shareUrl = `${RITGRAM_SITE_URL}/${username}/streak`
  const shareTitle =
    stats && stats.currentStreak > 0
      ? `${displayName} is on a ${stats.currentStreak}-day streak on Ritgram`
      : `${displayName}'s contribution streak on Ritgram`

  return (
    <div
      style={{
        minHeight: '100vh',
        background: 'var(--background)',
        display: 'flex',
        flexDirection: 'column',
        alignItems: 'center',
        padding: '48px 16px',
      }}
    >
      <div style={{ width: '100%', maxWidth: 640, display: 'flex', flexDirection: 'column', gap: 20 }}>
        <Link
          href={`/${username}`}
          style={{ fontSize: 14, color: 'var(--foreground-secondary)', textDecoration: 'none' }}
        >
          ← Back to profile
        </Link>

        <div
          style={{
            borderRadius: 16,
            overflow: 'hidden',
            border: '1px solid var(--border)',
          }}
        >
          {/* The real image at /<owner>/streak-card — plain <img>, same
              static PNG this page's og:image metadata already points to. */}
          {/* eslint-disable-next-line @next/next/no-img-element */}
          <img
            src={`/${username}/streak-card`}
            alt={shareTitle}
            width={1200}
            height={630}
            style={{ width: '100%', height: 'auto', display: 'block' }}
          />
        </div>

        <StreakShareActions shareUrl={shareUrl} shareTitle={shareTitle} />
      </div>
    </div>
  )
}
