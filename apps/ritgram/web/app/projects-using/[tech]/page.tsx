/**
 * /projects-using/[tech] — searchable public stack/topic pages.
 *
 * RIT idea #4 ("IDEAS 2026-12-04 (Jev-ranked) — Ritgram" in
 * plans/railyard.md, score 2.24): "discovery search: 'open source
 * projects using X'" — e.g. "projects using Supabase", "projects using
 * Neon". No new data source: this calls the already-live, public
 * `GET /v1/repositories/search` (backend/src/services/
 * repositoryService.ts), which already merges our own DB, a live GitHub
 * search, and a live Rithub-forge search for any query term.
 *
 * Async Server Component, not `'use client'`: the real repo list has to
 * be in the initial HTML for this to be worth anything as a crawlable
 * "projects using X" answer page — a client-only fetch (like the older,
 * hardcoded `app/topics/[slug]/page.tsx`) renders nothing for a crawler
 * that doesn't execute JS. `generateStaticParams` pre-renders the curated
 * catalogue at build time; any other slug still works (`dynamicParams`
 * stays true) but is marked `noindex` unless it actually found real repos,
 * so a long-tail miss can never become a thin/empty indexed page.
 */

import Link from 'next/link'
import type { Metadata } from 'next'
import { RITGRAM_SITE_URL } from '@/lib/site-config'
import { PROJECTS_USING_CATALOGUE, findProjectsUsingEntry } from '@/lib/projectsUsingCatalogue'

interface PageProps {
  params: { tech: string }
}

interface SearchRepo {
  owner: string
  name: string
  fullName: string
  description?: string | null
  stars?: number
  language?: string | null
  htmlUrl: string
  forge?: string
}

const MAX_REPOS = 24

async function fetchRepos(query: string): Promise<SearchRepo[]> {
  const apiUrl = process.env.NEXT_PUBLIC_API_URL ?? ''
  if (!apiUrl) return []
  try {
    const res = await fetch(`${apiUrl}/v1/repositories/search?q=${encodeURIComponent(query)}`, {
      next: { revalidate: 3600 },
    })
    if (!res.ok) return []
    const json = (await res.json()) as { repositories?: SearchRepo[] }
    return Array.isArray(json.repositories) ? json.repositories.slice(0, MAX_REPOS) : []
  } catch {
    return []
  }
}

function titleCase(slug: string): string {
  return slug
    .split('-')
    .map((part) => (part.length > 0 ? part[0].toUpperCase() + part.slice(1) : part))
    .join(' ')
}

export function generateStaticParams() {
  return PROJECTS_USING_CATALOGUE.map((entry) => ({ tech: entry.slug }))
}

export const dynamicParams = true

export async function generateMetadata({ params }: PageProps): Promise<Metadata> {
  const entry = findProjectsUsingEntry(params.tech)
  const name = entry?.name ?? titleCase(params.tech)
  const title = `Open source projects using ${name} — Ritgram`
  const description =
    entry?.description ?? `Real open-source projects on GitHub and Rithub that use ${name}.`
  const url = `${RITGRAM_SITE_URL}/projects-using/${params.tech}`

  // Only the curated catalogue is guaranteed non-thin content — anything
  // else gets indexed only once it actually returned real repos. This
  // `fetch` call is deduped against the identical one the page body below
  // makes (Next's Request Memoization: same URL/options, same render
  // pass -> one real network call), so computing it here too costs
  // nothing extra and lets `metadata.robots` (which the root layout's own
  // `index: true` default does NOT override, since a page-level export
  // always wins over a layout-level one) correctly suppress indexing
  // instead of emitting a second, conflicting raw <meta name="robots">
  // tag in the page body.
  const isCurated = Boolean(entry)
  const repos = isCurated ? [] : await fetchRepos(entry?.query ?? params.tech)
  const noindex = !isCurated && repos.length === 0

  return {
    title,
    description,
    alternates: { canonical: url },
    openGraph: { title, description, url, type: 'website' },
    twitter: { card: 'summary', title, description },
    ...(noindex ? { robots: { index: false, follow: true } } : {}),
  }
}

export default async function ProjectsUsingPage({ params }: PageProps) {
  const { tech } = params
  const entry = findProjectsUsingEntry(tech)
  const name = entry?.name ?? titleCase(tech)
  const query = entry?.query ?? tech
  const repos = await fetchRepos(query)

  return (
    <div className="min-h-screen bg-background">
      <div className="max-w-5xl mx-auto py-16 px-4">
        <p className="text-sm text-foreground-secondary mb-2">
          <Link href="/projects-using" className="hover:text-primary transition">
            Projects using
          </Link>
        </p>
        <h1 className="text-4xl font-bold mb-3 text-foreground">Projects using {name}</h1>
        <p className="text-lg text-foreground-secondary mb-10 max-w-2xl">
          {entry?.description ?? `Real open-source projects that use ${name}, found on GitHub and Rithub.`}
        </p>

        {repos.length === 0 ? (
          <p className="text-foreground-secondary">
            No matching projects found right now.{' '}
            <Link href="/search" className="text-primary underline">
              Try a broader search
            </Link>
            .
          </p>
        ) : (
          <div className="grid grid-cols-1 md:grid-cols-2 gap-4">
            {repos.map((repo) => (
              <a
                key={repo.htmlUrl}
                href={repo.htmlUrl}
                target="_blank"
                rel="noreferrer"
                className="bg-surface border border-border rounded-xl p-5 hover:border-primary/30 transition block"
              >
                <h2 className="font-bold text-foreground truncate">{repo.fullName}</h2>
                <p className="text-sm text-foreground-secondary line-clamp-2 mt-1">
                  {repo.description || 'No description'}
                </p>
                <div className="flex items-center gap-3 mt-3 text-xs text-foreground-secondary">
                  <span className="flex items-center gap-1">
                    <svg className="w-3.5 h-3.5" fill="currentColor" viewBox="0 0 20 20">
                      <path d="M9.049 2.927c.3-.921 1.603-.921 1.902 0l1.07 3.292a1 1 0 00.95.69h3.462c.969 0 1.371 1.24.588 1.81l-2.8 2.034a1 1 0 00-.364 1.118l1.07 3.292c.3.921-.755 1.688-1.54 1.118l-2.8-2.034a1 1 0 00-1.175 0l-2.8 2.034c-.784.57-1.838-.197-1.539-1.118l1.07-3.292a1 1 0 00-.364-1.118L2.98 8.72c-.783-.57-.38-1.81.588-1.81h3.461a1 1 0 00.951-.69l1.07-3.292z" />
                    </svg>
                    {(repo.stars ?? 0).toLocaleString()}
                  </span>
                  {repo.language && <span>{repo.language}</span>}
                </div>
              </a>
            ))}
          </div>
        )}

        <p className="text-xs text-foreground-secondary mt-12">
          Sourced live from GitHub and{' '}
          <a href="https://rithub.dev" className="underline" target="_blank" rel="noreferrer">
            Rithub
          </a>
          .
        </p>
      </div>
    </div>
  )
}
