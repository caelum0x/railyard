import type { Metadata } from 'next'
import type { ReactNode } from 'react'

interface LayoutProps {
  children: ReactNode
  params: Promise<{ owner: string }>
}

export async function generateMetadata({ params }: { params: Promise<{ owner: string }> }): Promise<Metadata> {
  const { owner: username } = await params
  return {
    title: `@${username} on Ritgram`,
    description: `View @${username}'s posts, projects, and GitHub profile on Ritgram.`,
    // Atom feed autodiscovery (RIT idea #2, 2026-12-05) — the one `<link
    // rel="alternate">` a feed reader needs to find this user's feed
    // straight from the profile page's own <head>.
    alternates: {
      types: {
        'application/atom+xml': `https://ritgram.rithub.dev/${username}/feed.xml`,
      },
    },
    openGraph: {
      title: `@${username} on Ritgram`,
      description: `View @${username}'s posts, projects, and GitHub profile on Ritgram.`,
      url: `https://ritgram.rithub.dev/${username}`,
      type: 'profile',
    },
    twitter: {
      card: 'summary',
      title: `@${username} on Ritgram`,
      description: `View @${username}'s posts, projects, and GitHub profile on Ritgram.`,
    },
  }
}

export default function UserProfileLayout({ children }: LayoutProps) {
  return <>{children}</>
}
