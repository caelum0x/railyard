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
    openGraph: {
      title: `@${username} on Ritgram`,
      description: `View @${username}'s posts, projects, and GitHub profile on Ritgram.`,
      url: `https://ritgram.ereboslab.com/${username}`,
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
