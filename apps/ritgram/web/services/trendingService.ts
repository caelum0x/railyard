import api from './api'

export type TrendingTier = 'HOT_NOW' | 'TRENDING_TODAY' | 'THIS_WEEK' | 'RISING_STARS'

interface TrendingParams {
  // Wire-level value sent to the backend: lowercase hot|today|week|rising
  // (see trendingQueryValidator), NOT the uppercase `TrendingTier` UI enum
  // below -- callers must convert via lib/trendingTier.ts's
  // `TRENDING_TIER_MAP` before passing this in (RIT-PH follow-up,
  // 2026-12-04; the old `TrendingTier` typing here let every call site pass
  // the UI enum straight through, which always 400'd).
  tier?: string
  language?: string
  topic?: string
  limit?: number
  offset?: number
}

export const trendingService = {
  getPosts: async (params?: TrendingParams) => {
    const { data } = await api.get('/v1/trending/posts', { params })
    return data?.data ?? data
  },

  getRepos: async (params?: TrendingParams) => {
    const { data } = await api.get('/v1/trending/repos', { params })
    return data?.data ?? data
  },

  getCreators: async (params?: TrendingParams) => {
    const { data } = await api.get('/v1/trending/creators', { params })
    return data?.data ?? data
  },
}
