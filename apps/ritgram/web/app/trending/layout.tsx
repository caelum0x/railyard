import type { Metadata } from 'next'
import type { ReactNode } from 'react'
import { RITGRAM_SITE_URL } from '@/lib/site-config'

/**
 * `/trending/page.tsx` is a client component ('use client'), which cannot
 * export `generateMetadata` itself -- this layout exists purely to attach
 * the trending-feed `<link rel="alternate">` (RIT idea #2, 2026-12-05) to
 * this route's real <head> without touching that page's existing client
 * logic.
 */
export const metadata: Metadata = {
  alternates: {
    types: {
      'application/atom+xml': `${RITGRAM_SITE_URL}/trending/feed.xml`,
    },
  },
}

export default function TrendingLayout({ children }: { children: ReactNode }) {
  return <>{children}</>
}
