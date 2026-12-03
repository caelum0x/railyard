import type { MetadataRoute } from 'next'
import { RITGRAM_SITE_URL as SITE_URL } from '@/lib/site-config'
import { buildRepoPath } from '@/utils/repositoryRouting'

// Static, always-public marketing/discovery routes.
const STATIC_ROUTES = [
  '',
  '/explore',
  '/discover',
  '/trending',
  '/search',
  '/pricing',
  '/about',
  '/terms',
  '/privacy-policy',
  '/docs/import-from-github',
  '/docs/rithub-vs-github',
  '/docs/rithub-vs-gitlab',
  '/docs/rithub-vs-codeberg',
  '/docs/github-account-suspended',
  '/docs/rit',
  '/docs/badge',
]

interface SitemapRepository {
  owner: string
  name: string
  updatedAt?: string
}

/**
 * Repo profile pages (`/[owner]/[name]`) used to be intentionally left out
 * of this sitemap (see the old comment here) rather than querying the
 * database at build/request time. They're now included via the backend's
 * dedicated `GET /v1/repositories/sitemap` route (public, DB-filtered to
 * `isPrivate: false` + `status: 'active'` — see
 * `repositoryService.listPublicForSitemap`), capped at a few thousand
 * rows. Fails soft to the static routes alone if the backend is slow or
 * unreachable, so a backend hiccup never breaks the whole sitemap.
 */
async function fetchSitemapRepos(): Promise<SitemapRepository[]> {
  const apiUrl = process.env.NEXT_PUBLIC_API_URL ?? ''
  if (!apiUrl) return []

  try {
    const res = await fetch(`${apiUrl}/v1/repositories/sitemap`, {
      next: { revalidate: 3600 },
    })
    if (!res.ok) return []
    const json = (await res.json()) as { repositories?: SitemapRepository[] }
    return Array.isArray(json.repositories) ? json.repositories : []
  } catch {
    return []
  }
}

export default async function sitemap(): Promise<MetadataRoute.Sitemap> {
  const now = new Date()
  const staticEntries: MetadataRoute.Sitemap = STATIC_ROUTES.map((path) => ({
    url: `${SITE_URL}${path}`,
    lastModified: now,
    changeFrequency: path === '' ? 'daily' : 'weekly',
    priority: path === '' ? 1 : 0.7,
  }))

  const repos = await fetchSitemapRepos()
  const repoEntries: MetadataRoute.Sitemap = repos
    .filter((repo) => repo.owner && repo.name)
    .map((repo) => ({
      url: `${SITE_URL}${buildRepoPath(repo.owner, repo.name)}`,
      lastModified: repo.updatedAt ? new Date(repo.updatedAt) : now,
      changeFrequency: 'weekly',
      priority: 0.6,
    }))

  return [...staticEntries, ...repoEntries]
}
