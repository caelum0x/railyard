/**
 * /projects-using — index of the curated stack pages (RIT idea #4, see
 * [tech]/page.tsx's header comment for the full build context). Plain
 * static Server Component, no fetch: just links into the real,
 * individually-rendered `/projects-using/<slug>` pages.
 */

import Link from 'next/link'
import type { Metadata } from 'next'
import { RITGRAM_SITE_URL } from '@/lib/site-config'
import { PROJECTS_USING_CATALOGUE } from '@/lib/projectsUsingCatalogue'

export const metadata: Metadata = {
  title: 'Projects using… — Ritgram',
  description: 'Real open-source projects on GitHub and Rithub, browsed by the stack they use.',
  alternates: { canonical: `${RITGRAM_SITE_URL}/projects-using` },
}

export default function ProjectsUsingIndexPage() {
  return (
    <div className="min-h-screen bg-background">
      <div className="max-w-5xl mx-auto py-16 px-4">
        <h1 className="text-4xl font-bold mb-3 text-foreground">Projects using…</h1>
        <p className="text-lg text-foreground-secondary mb-10 max-w-2xl">
          Real open-source projects, browsed by the stack they&apos;re built on.
        </p>
        <div className="grid grid-cols-2 md:grid-cols-3 gap-3">
          {PROJECTS_USING_CATALOGUE.map((entry) => (
            <Link
              key={entry.slug}
              href={`/projects-using/${entry.slug}`}
              className="bg-surface border border-border rounded-xl px-4 py-3 text-foreground hover:border-primary/30 hover:text-primary transition text-sm font-medium"
            >
              {entry.name}
            </Link>
          ))}
        </div>
      </div>
    </div>
  )
}
