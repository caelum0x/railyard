/**
 * UserProfilePage — /[owner]
 *
 * Async Server Component: fetches the profile and calls Next's `notFound()`
 * BEFORE any HTML is streamed to the client. This is the fix for a real bug
 * (found 2026-11-17): the previous version of this page was a `'use client'`
 * component that rendered a 200 OK loading skeleton immediately and only
 * discovered a missing profile after hydration + a client-side fetch, so a
 * plain HTTP request (curl, a crawler, any non-JS client) got a 200 for
 * literally any path under `/[owner]` — including paths that don't exist.
 * `/[owner]/[name]/page.tsx` (the repo-detail route one level down) already
 * used this same async-Server-Component + `notFound()` pattern correctly;
 * this brings the top-level profile route in line with it.
 *
 * All interactive state (follow button, tab switching, lazy-loaded
 * posts/repos/liked, contribution-year picker) now lives in the client
 * island `ProfileClient`, which receives the already-verified profile as a
 * prop — see `./ProfileClient.tsx` and `./profileApi.ts`.
 */

import { notFound } from 'next/navigation'
import { fetchProfile } from './profileApi'
import { ProfileClient } from './ProfileClient'

interface PageProps {
  params: { owner: string }
}

export default async function UserProfilePage({ params }: PageProps) {
  const { owner: username } = params
  const { profile, is404 } = await fetchProfile(username)

  if (is404) notFound()

  if (!profile) {
    // Fetch failed for a reason other than "doesn't exist" (e.g. backend
    // temporarily unreachable) — a transient error, not a 404.
    return (
      <div
        style={{
          minHeight: '100vh',
          background: '#0F0F1A',
          display: 'flex',
          alignItems: 'center',
          justifyContent: 'center',
        }}
      >
        <p style={{ color: '#9994C4' }}>Could not load profile.</p>
      </div>
    )
  }

  return <ProfileClient key={username} username={username} initialProfile={profile} />
}
