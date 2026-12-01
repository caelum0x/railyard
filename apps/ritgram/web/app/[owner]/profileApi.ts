/**
 * Shared data-fetching + types for the `/[owner]` user-profile route.
 *
 * Split out of page.tsx (2026-11-17) so the existence check — `fetchProfile`
 * returning `is404: true` — can run on the SERVER, inside the async Server
 * Component in `page.tsx`, before any HTML is sent. These are plain
 * functions with no 'use client' directive, so they run correctly both
 * server-side (page.tsx's initial render) and client-side (ProfileClient's
 * lazy tab loads for posts/repos/liked/contributions).
 */

export const API_URL =
  (typeof process !== 'undefined' && process.env?.NEXT_PUBLIC_API_URL) ||
  'http://localhost:4000/api'

export interface SocialLink {
  url: string
  platform: string
}

export interface UserProfile {
  id: string
  username: string
  displayName?: string
  bio?: string
  avatar?: string
  location?: string
  website?: string
  postsCount: number
  snippetsCount: number
  followersCount: number
  followingCount: number
  reposCount: number
  starsCount: number
  isFollowing: boolean
  socialLinks: SocialLink[]
  // legacy field aliases accepted from the API
  posts?: number
  snippets?: number
  followers?: number
  following?: number
  repos?: number
  stars?: number
  links?: SocialLink[]
}

export interface Contribution {
  date: string
  count: number
}

export interface Post {
  id: string
  content?: string
  mediaUrl?: string
  mediaUrls?: string[]
  createdAt: string
  likesCount: number
  commentsCount: number
  user: { id: string; username: string; avatar?: string }
}

export interface Repo {
  id: string
  name: string
  fullName?: string
  description?: string
  stars: number
  language?: string
  owner?: string
  /** Which forge this repo lives on — 'github' (default) or 'gitea' (Rithub; the literal value stays 'gitea' — see ritgram backend ARCHITECTURE.md). */
  forge?: string
}

export type TabId = 'posts' | 'repositories' | 'liked'

export async function fetchProfile(
  username: string,
): Promise<{ profile: UserProfile | null; is404: boolean }> {
  try {
    const res = await fetch(`${API_URL}/v1/users/${username}`, {
      next: { revalidate: 30 },
    })
    if (res.status === 404) return { profile: null, is404: true }
    if (!res.ok) return { profile: null, is404: false }
    const data = await res.json()
    // normalise legacy field names
    const profile: UserProfile = {
      ...data,
      postsCount: data.postsCount ?? data.posts ?? 0,
      snippetsCount: data.snippetsCount ?? data.snippets ?? 0,
      followersCount: data.followersCount ?? data.followers ?? 0,
      followingCount: data.followingCount ?? data.following ?? 0,
      reposCount: data.reposCount ?? data.repos ?? 0,
      starsCount: data.starsCount ?? data.stars ?? 0,
      socialLinks: data.socialLinks ?? data.links ?? [],
    }
    return { profile, is404: false }
  } catch {
    return { profile: null, is404: false }
  }
}

export async function fetchContributions(
  username: string,
  year: number,
): Promise<Contribution[]> {
  try {
    const res = await fetch(
      `${API_URL}/v1/users/${username}/contributions?year=${year}`,
    )
    if (!res.ok) return []
    const data = await res.json()
    const raw: unknown = data.contributions ?? data ?? []
    if (!Array.isArray(raw)) return []
    return raw
      .filter(
        (c): c is Contribution =>
          typeof c === 'object' &&
          c !== null &&
          typeof (c as Contribution).date === 'string' &&
          typeof (c as Contribution).count === 'number',
      )
      .map((c) => ({ date: c.date, count: c.count }))
  } catch {
    return []
  }
}

export async function fetchUserPosts(username: string): Promise<Post[]> {
  try {
    // `/v1/users/:username/posts` doesn't exist on the backend (404 for every
    // profile) — the real route is the plain posts list filtered by
    // `username`.
    const res = await fetch(`${API_URL}/v1/posts?username=${encodeURIComponent(username)}&limit=50`)
    if (!res.ok) return []
    const data = await res.json()
    return data.posts ?? data ?? []
  } catch {
    return []
  }
}

export async function fetchUserRepos(username: string): Promise<Repo[]> {
  try {
    const res = await fetch(`${API_URL}/v1/users/${username}/repositories`)
    if (!res.ok) return []
    const data = await res.json()
    return data.repositories ?? data ?? []
  } catch {
    return []
  }
}

export async function fetchLikedPosts(username: string): Promise<Post[]> {
  try {
    const res = await fetch(`${API_URL}/v1/users/${username}/liked-posts`)
    if (!res.ok) return []
    const data = await res.json()
    return data.posts ?? data ?? []
  } catch {
    return []
  }
}
