import type { Metadata } from 'next'
import type { ReactNode } from 'react'
import { RITGRAM_SITE_URL } from '@/lib/site-config'

interface LayoutProps {
  children: ReactNode
  params: Promise<{ owner: string }>
}

/**
 * The PH-launch shareable streak card's metadata: `og:image`/Twitter-card
 * point at `/[owner]/streak-card` (the real server-rendered PNG, same
 * pattern as `/[owner]/layout.tsx`'s profile metadata, one level down).
 * `summary_large_image` (not the profile page's plain `summary`) so X/
 * LinkedIn unfurl the full 1200x630 card, not a small thumbnail.
 */
export async function generateMetadata({
  params,
}: {
  params: Promise<{ owner: string }>
}): Promise<Metadata> {
  const { owner: username } = await params
  const title = `@${username}'s streak on Ritgram`
  const description = `Real contribution streak and stats for @${username} on Ritgram.`
  const imageUrl = `${RITGRAM_SITE_URL}/${username}/streak-card`

  return {
    title,
    description,
    openGraph: {
      title,
      description,
      url: `${RITGRAM_SITE_URL}/${username}/streak`,
      type: 'website',
      images: [{ url: imageUrl, width: 1200, height: 630, alt: title }],
    },
    twitter: {
      card: 'summary_large_image',
      title,
      description,
      images: [imageUrl],
    },
  }
}

export default function StreakShareLayout({ children }: LayoutProps) {
  return <>{children}</>
}
