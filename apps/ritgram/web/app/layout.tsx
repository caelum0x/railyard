import type { Metadata, Viewport } from 'next'
import './globals.css'
import { Providers } from './providers'
import ConditionalLayout from './ConditionalLayout'
import { RegisterSW } from './register-sw'
import { AppShortcutsProvider } from '@/components/AppShortcutsProvider'
import { RealtimeToast } from '@/components/RealtimeToast'

// `next/font/google` (Space_Grotesk) fetches the font over the network at
// *build* time; on a CPU-constrained box (railyard-box: 2 vCPU, shared with
// every other Railyard service) that fetch consistently timed out
// ("Failed to fetch `Space Grotesk` from Google Fonts") even though a plain
// `curl` to the same URL from the same host succeeded instantly — repro'd
// 4/4 times, including with `docker build --network=host`, blocking every
// production build. Dropped the network dependency: `globals.css` and
// `tailwind.config.js` already list 'Space Grotesk' first in a real CSS
// font-family stack (not the Next-generated CSS variable), so simply not
// injecting the Next font class falls straight through to the next listed
// system font (-apple-system/Segoe UI/sans-serif) with no further change.

export const viewport: Viewport = {
  themeColor: '#7C3AED',
}

export const metadata: Metadata = {
  metadataBase: new URL(process.env.NEXT_PUBLIC_SITE_URL || 'https://ritgram.ereboslab.com'),
  title: {
    default: 'Ritgram - Where Code Becomes Community',
    template: '%s | Ritgram',
  },
  description: 'The social platform for developers. Share GitHub projects, discover trending repositories, connect with developers worldwide, and build your coding portfolio.',
  keywords: ['developer social network', 'GitHub', 'code sharing', 'developer community', 'open source', 'coding portfolio'],
  authors: [{ name: 'Ritgram' }],
  manifest: '/manifest.json',
  appleWebApp: {
    capable: true,
    statusBarStyle: 'black-translucent',
    title: 'Ritgram',
  },
  openGraph: {
    type: 'website',
    locale: 'en_US',
    url: 'https://ritgram.ereboslab.com',
    siteName: 'Ritgram',
    title: 'Ritgram - Where Code Becomes Community',
    description: 'The social platform for developers. Share GitHub projects, discover trending repositories, and connect with developers worldwide.',
    images: [
      {
        url: '/og-image.png',
        width: 1200,
        height: 630,
        alt: 'Ritgram - Where Code Becomes Community',
      },
    ],
  },
  twitter: {
    card: 'summary_large_image',
    title: 'Ritgram - Where Code Becomes Community',
    description: 'The social platform for developers. Share GitHub projects, discover trending repositories, and connect with developers worldwide.',
    // No `images` here (found + fixed 2026-11-17): `/og-image.png` is not a
    // real file -- there's only the file-convention `app/opengraph-image.tsx`
    // route, and Next.js only lets that convention auto-fill `og:image`, not
    // `twitter:image`, once an explicit `twitter.images` array is present.
    // Confirmed live: og:image correctly resolved to
    // `/opengraph-image?<hash>` (200) while twitter:image pointed at the
    // nonexistent `/og-image.png` (404). Omitting `images` here lets
    // Next.js fall back to the same opengraph-image route for Twitter too.
  },
  robots: {
    index: true,
    follow: true,
  },
}

export default function RootLayout({
  children,
}: {
  children: React.ReactNode
}) {
  return (
    <html lang="en">
      <body>
        <Providers>
          <AppShortcutsProvider>
            <ConditionalLayout>
              {children}
            </ConditionalLayout>
            {/* Global SSE-driven toast stack — renders only when authenticated. */}
            <RealtimeToast />
          </AppShortcutsProvider>
        </Providers>
        <RegisterSW />
      </body>
    </html>
  )
}
