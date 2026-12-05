/**
 * Curated stack catalogue for `/projects-using/[tech]` — RIT idea #4
 * ("IDEAS 2026-12-04 (Jev-ranked) — Ritgram" in plans/railyard.md, score
 * 2.24, "discovery search: 'open source projects using X'").
 *
 * Each entry is a real search query handed to the already-live
 * `GET /v1/repositories/search` endpoint (backend/src/services/
 * repositoryService.ts), which merges our own DB (any repo whose
 * `topics`/description mention the term), a live GitHub repo search, and
 * a live Rithub-forge search — no new data source, no fake numbers. The
 * `query` field is tuned per-entry only to cut irrelevant hits (e.g.
 * "neon" alone also matches neon-sign/neon-color repos; "neon postgres"
 * doesn't), never to fabricate content.
 *
 * `dynamicParams` on the `[tech]` route stays true: a slug outside this
 * list still renders (same live search, slug used verbatim as the query)
 * so a long-tail "projects using <anything>" request still gets a real
 * answer, but only these curated slugs are pre-rendered/sitemapped and
 * get an indexable (non-noindex) page — see page.tsx.
 */

export interface ProjectsUsingEntry {
  /** URL slug, e.g. "supabase" -> /projects-using/supabase */
  slug: string
  /** Display name, e.g. "Supabase" */
  name: string
  /** Search query sent to the repository search endpoint. */
  query: string
  /** One real, factual sentence — no invented stats. */
  description: string
}

export const PROJECTS_USING_CATALOGUE: ProjectsUsingEntry[] = [
  {
    slug: 'supabase',
    name: 'Supabase',
    query: 'supabase',
    description: 'Open-source projects built on Supabase — Postgres, auth, storage, and realtime in one backend.',
  },
  {
    slug: 'neon',
    name: 'Neon',
    query: 'neon postgres',
    description: 'Open-source projects built on Neon — serverless Postgres with branching and autoscaling.',
  },
  {
    slug: 'prisma',
    name: 'Prisma',
    query: 'prisma orm',
    description: 'Open-source projects using Prisma, the type-safe Node.js and TypeScript ORM.',
  },
  {
    slug: 'clerk',
    name: 'Clerk',
    query: 'clerk auth nextjs',
    description: 'Open-source projects using Clerk for authentication and user management.',
  },
  {
    slug: 'stripe',
    name: 'Stripe',
    query: 'stripe payments',
    description: 'Open-source projects integrating Stripe for payments and billing.',
  },
  {
    slug: 'tailwindcss',
    name: 'Tailwind CSS',
    query: 'tailwindcss',
    description: 'Open-source projects styled with Tailwind CSS, the utility-first CSS framework.',
  },
  {
    slug: 'nextjs',
    name: 'Next.js',
    query: 'nextjs',
    description: 'Open-source projects built with Next.js, the React framework for production.',
  },
  {
    slug: 'cloudflare-workers',
    name: 'Cloudflare Workers',
    query: 'cloudflare workers',
    description: 'Open-source projects deployed on Cloudflare Workers, the edge compute platform.',
  },
  {
    slug: 'drizzle',
    name: 'Drizzle ORM',
    query: 'drizzle orm typescript',
    description: 'Open-source projects using Drizzle, the lightweight TypeScript ORM.',
  },
  {
    slug: 'vercel-ai-sdk',
    name: 'Vercel AI SDK',
    query: 'vercel ai sdk',
    description: 'Open-source projects built with the Vercel AI SDK for streaming LLM responses.',
  },
]

export function findProjectsUsingEntry(slug: string): ProjectsUsingEntry | undefined {
  const normalized = slug.toLowerCase()
  return PROJECTS_USING_CATALOGUE.find((entry) => entry.slug === normalized)
}
