'use client';

import { useState } from 'react';
import { repoService } from '@/services/repoService';
import type { ForgeKind } from '@/lib/forge';

interface FollowRepoButtonProps {
  owner: string;
  name: string;
  /** Which forge this repo resolved to — the parent page already knows this
   * (see `resolved.forge` in `[owner]/[name]/page.tsx`). Required so the
   * follow/unfollow call targets the same repository row the page rendered
   * instead of defaulting to a `github`-only lookup. */
  forge: ForgeKind;
  /** Initial state from the server, when known — the canonical repo page
   * renders this for anonymous visitors too, so it defaults to `false`. */
  initialFollowing?: boolean;
}

/**
 * Real root cause of this button doing nothing (RIT-ACT, 2026-12-03):
 * it called `${apiUrl}/api/v1/social/follow` directly with `fetch()` — a
 * double `/api` segment (NEXT_PUBLIC_API_URL already ends in `/api`, same
 * class of bug `[owner]/[name]/page.tsx`'s own repo fetch had and was
 * already fixed for) on top of an endpoint that doesn't exist at all
 * (`/api/v1/social/follow` — the real route is
 * `POST/DELETE /api/v1/repositories/:owner/:name/follow`,
 * `backend/src/routes/repositories.ts`). It also sent no credentials, so
 * even a corrected URL would 401 for a signed-in user. `repoService.follow`/
 * `unfollow` (`services/repoService.ts`) already hit the real route through
 * the shared `api` axios client (auto `/v1` prefix, `withCredentials: true`
 * for the httpOnly session cookie) — the exact same call `components/
 * RepoCard.tsx`'s own working follow button already makes. Reusing it here
 * instead of a second hand-rolled `fetch()` fixes the button and keeps one
 * place that knows the real contract — same error handling as `components/
 * RepoCard.tsx`'s own follow button (catch + log; an anonymous click 401s
 * and the global axios interceptor in `services/api.ts` already leaves
 * public pages alone rather than force-navigating the visitor away).
 *
 * A second real gap found live in the same pass: the backend's follow
 * lookup defaults to the `github` forge when no `?forge=` is sent, and
 * every real repo here is on the other forge, not `github` — so even the
 * corrected endpoint 404'd (`repository_not_found`) until the resolved
 * `forge` this page already has was threaded through to
 * `repoService.follow`/`unfollow` (see `forgeQuery` in `repoService.ts`).
 */
export default function FollowRepoButton({ owner, name, forge, initialFollowing = false }: FollowRepoButtonProps) {
  const [following, setFollowing] = useState(initialFollowing);
  const [loading, setLoading] = useState(false);

  const handleFollow = async () => {
    setLoading(true);
    try {
      if (following) {
        await repoService.unfollow(owner, name, forge);
      } else {
        await repoService.follow(owner, name, forge);
      }
      setFollowing((prev) => !prev);
    } catch (err: unknown) {
      console.error('Follow error', err);
    } finally {
      setLoading(false);
    }
  };

  return (
    <button
      onClick={handleFollow}
      disabled={loading}
      style={{
        backgroundColor: following ? 'transparent' : 'var(--primary)',
        color: following ? 'var(--primary)' : '#FFFFFF',
        border: `1px solid var(--primary)`,
        cursor: loading ? 'not-allowed' : 'pointer',
        opacity: loading ? 0.7 : 1,
      }}
      className="px-5 py-2 rounded-lg text-sm font-semibold transition-all hover:opacity-90 active:scale-95"
    >
      {loading ? 'Loading…' : following ? 'Following' : 'Follow Repo'}
    </button>
  );
}
