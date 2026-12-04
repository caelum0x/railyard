/**
 * Single source of truth for mapping this app's own trending-tier UI values
 * to the backend's accepted `tier` query param. `GET /v1/trending/*`'s
 * `trendingQueryValidator` only accepts lowercase `hot|today|week|rising`
 * (case-sensitive `isIn` check, runs before the controller's own more
 * lenient alias parsing ever sees the request) -- anything else 400s.
 *
 * `app/trending/page.tsx` already carried a correct mapping for its own
 * 3-value time filter; `app/explore/page.tsx` and
 * `app/explore/trending/page.tsx` were still sending the old pre-fix
 * uppercase `TrendingTier` enum values straight through (RIT-PH follow-up,
 * 2026-12-04) -- every call site now imports from here instead of each
 * keeping its own copy.
 */
import type { TrendingTier } from '@/services/trendingService'

/** This app's own 3-value time-filter UI (trending page tabs). */
export type TimeFilter = 'today' | 'week' | 'month'

/** `TimeFilter` -> backend `tier` value. No "month" bucket on the backend -- falls back to "week". */
export const TIER_MAP: Record<TimeFilter, string> = {
  today: 'today',
  week: 'week',
  month: 'week',
}

/** `trendingService`'s 4-value `TrendingTier` UI enum -> backend `tier` value. */
export const TRENDING_TIER_MAP: Record<TrendingTier, string> = {
  HOT_NOW: 'hot',
  TRENDING_TODAY: 'today',
  THIS_WEEK: 'week',
  RISING_STARS: 'rising',
}
