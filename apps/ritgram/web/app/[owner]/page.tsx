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
 * Second bug found the same day, live-verified after the first fix deployed:
 * the page component's own `notFound()` above was NOT enough on its own.
 * `app/loading.tsx` exists at the root of the app and applies to every route
 * (including this one) that has no more specific `loading.tsx` of its own,
 * which makes Next.js stream an instant 200 OK loading-skeleton *shell*
 * before this async component (and its `notFound()` call) has resolved —
 * and once that shell has started streaming, the response's HTTP status is
 * already locked at 200, no matter what the deferred content later throws.
 * Confirmed live: curl on a brand-new, never-requested `/[owner]` value
 * still returned 200 with the loading-skeleton HTML, immediately after
 * confirming the backend API itself correctly 404s for that username.
 * `generateMetadata` below runs *before* any part of the route streams
 * (it has to, since it fills in `<head>`), so it is not subject to the same
 * loading.tsx/Suspense deferral — calling `notFound()` there sets a real
 * 404 status. `fetchProfile`'s `fetch()` call is automatically memoized by
 * Next.js per request, so this does not double the network call.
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

export async function generateMetadata({ params }: PageProps) {
  const { is404 } = await fetchProfile(params.owner)
  if (is404) notFound()
  return {}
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
