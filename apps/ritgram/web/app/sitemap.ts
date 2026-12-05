import type { MetadataRoute } from 'next'
import { RITGRAM_SITE_URL as SITE_URL } from '@/lib/site-config'
import { buildRepoPath } from '@/utils/repositoryRouting'
import { PROJECTS_USING_CATALOGUE } from '@/lib/projectsUsingCatalogue'

// Forces this route to run at request time, never at `next build` time.
// Without this, Next.js statically pre-renders `sitemap()` during the
// build — in this repo's own Docker build, the `web` image's build stage
// has no running `backend` container to fetch from, so `fetchSitemapRepos`
// below would always return `[]` at build time and (with no dynamic API
// used elsewhere in this file) Next would cache that empty result via ISR
// for the `fetch` call's own `revalidate` window instead of ever hitting
// the real, already-running backend. Confirmed live, 2026-12-03: deployed
// without this, GET /sitemap.xml served only the 16 static routes with 0
// repo URLs even though the backend's /v1/repositories/sitemap endpoint
// itself returned real data over curl.
export const dynamic = 'force-dynamic'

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
  '/projects-using',
  ...PROJECTS_USING_CATALOGUE.map((entry) => `/projects-using/${entry.slug}`),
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
