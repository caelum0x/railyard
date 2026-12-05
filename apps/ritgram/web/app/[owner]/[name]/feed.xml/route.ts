/**
 * GET /<owner>/<name>/feed.xml
 *
 * Plain Atom feed of a repository's real activity on Ritgram (posts about
 * the repo) — the "per repo" half of RIT idea #2 (Jev score 2.30, "is
 * there an RSS feed for X") from "IDEAS 2026-12-04 (Jev-ranked) — Ritgram"
 * in plans/railyard.md.
 *
 * Reuses the exact same forge-probe lookup and `/v1/repositories/:owner/
 * :name/posts` call the real repo page (`../page.tsx`) already makes
 * (not re-exported from that page — Next.js page modules only reliably
 * expose `default`/`generateMetadata`, so this duplicates the small lookup
 * rather than importing from a page file) — no new backend route, no
 * invented data. A private or unresolvable repo fails closed to a plain
 * 404, the same stance the repo page itself takes via `notFound()`.
 */

import { NextRequest } from 'next/server'
import { RIT_FORGE, type ForgeKind } from '@/lib/forge'
import { RITGRAM_SITE_URL } from '@/lib/site-config'
import { buildRepoPath } from '@/utils/repositoryRouting'
import { buildAtomFeed, deriveEntryTitle, type FeedEntryInput } from '@/lib/feedXml'

export const runtime = 'nodejs'

const SITE_HOST = new URL(RITGRAM_SITE_URL).host
const MAX_ENTRIES = 30
const MAX_SEGMENT_LEN = 100
const FORGE_PROBE_ORDER: ForgeKind[] = ['github', RIT_FORGE]

interface RawRepository {
  id: string
  owner: string
  name: string
  fullName: string
  description: string | null
}

interface RepoApiResponse {
  data?: { repository: RawRepository }
  repository?: RawRepository
}

interface RepoPost {
  id: string
  content: string | null
  createdAt: string
  user: { username: string } | null
}

async function fetchRepositoryOnForge(
  owner: string,
  name: string,
  forge: ForgeKind,
): Promise<{ repository: RawRepository; forge: ForgeKind } | null> {
  const apiUrl = process.env.NEXT_PUBLIC_API_URL ?? ''
  const forgeQuery = forge === 'github' ? '' : `?forge=${encodeURIComponent(forge)}`
  const url = `${apiUrl}/v1/repositories/${owner}/${name}${forgeQuery}`
  try {
    const res = await fetch(url, { cache: 'no-store' })
    if (!res.ok) return null
    const json = (await res.json()) as RepoApiResponse
    const raw = json.data?.repository ?? json.repository
    return raw ? { repository: raw, forge } : null
  } catch {
    return null
  }
}

async function fetchRepository(
  owner: string,
  name: string,
): Promise<{ repository: RawRepository; forge: ForgeKind } | null> {
  for (const forge of FORGE_PROBE_ORDER) {
    const resolved = await fetchRepositoryOnForge(owner, name, forge)
    if (resolved) return resolved
  }
  return null
}

async function fetchRepoPosts(owner: string, name: string, forge: ForgeKind): Promise<RepoPost[]> {
  const apiUrl = process.env.NEXT_PUBLIC_API_URL ?? ''
  const forgeQuery = forge === 'github' ? '' : `&forge=${encodeURIComponent(forge)}`
  const url = `${apiUrl}/v1/repositories/${owner}/${name}/posts?limit=${MAX_ENTRIES}${forgeQuery}`
  try {
    const res = await fetch(url, { cache: 'no-store' })
    if (!res.ok) return []
    const json = (await res.json()) as { posts?: RepoPost[] }
    return Array.isArray(json.posts) ? json.posts : []
  } catch {
    return []
  }
}

function toFeedEntry(post: RepoPost, fullName: string): FeedEntryInput {
  const content = (post.content ?? '').trim()
  return {
    guid: post.id,
    title: deriveEntryTitle(content, `Activity on ${fullName}`),
    link: `${RITGRAM_SITE_URL}/post/${post.id}`,
    published: post.createdAt,
    summary: content.length > 0 ? content : `New activity on ${fullName}.`,
    authorName: post.user?.username ? `@${post.user.username}` : undefined,
  }
}

function isValidSegment(value: string): boolean {
  return value.length > 0 && value.length <= MAX_SEGMENT_LEN && !/[/\s]/.test(value)
}

export async function GET(
  _req: NextRequest,
  { params }: { params: { owner: string; name: string } },
) {
  const owner = decodeURIComponent(params.owner || '').trim()
  const name = decodeURIComponent(params.name || '').trim()

  if (!isValidSegment(owner) || !isValidSegment(name)) {
    return new Response('invalid repository', { status: 400 })
  }

  const resolved = await fetchRepository(owner, name)
  if (!resolved) {
    return new Response('repository not found', { status: 404 })
  }

  const { repository, forge } = resolved
  const fullName = repository.fullName || `${owner}/${name}`
  const posts = await fetchRepoPosts(owner, name, forge)
  const entries = posts.slice(0, MAX_ENTRIES).map((post) => toFeedEntry(post, fullName))

  const repoPath = buildRepoPath(owner, name)
  const xml = buildAtomFeed({
    host: SITE_HOST,
    feedSlug: `repo-${owner}-${name}`,
    title: `${fullName} on Ritgram`,
    subtitle: repository.description?.trim() || `Activity on ${fullName}.`,
    alternateUrl: `${RITGRAM_SITE_URL}${repoPath}`,
    selfUrl: `${RITGRAM_SITE_URL}${repoPath}/feed.xml`,
    entries,
  })

  return new Response(xml, {
    headers: {
      'Content-Type': 'application/atom+xml; charset=utf-8',
      'Cache-Control': 'public, max-age=300, s-maxage=600',
    },
  })
}
