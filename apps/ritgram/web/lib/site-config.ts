/**
 * Single source of truth for Ritgram's own domain and the Rithub engine's
 * domain it integrates with (OAuth, "View on Rithub" links). These are two
 * real, different hosts — collapsing them into one value would send the
 * Rithub sign-in redirect to the wrong site — so this module exposes both,
 * each still reading its existing env var name (kept as a fallback input
 * so already-configured live deploys keep working unchanged) with one
 * consistent literal fallback when the env var is unset.
 *
 * Before this module existed, three different places answered "what's our
 * URL": NEXT_PUBLIC_SITE_URL (used in layout.tsx/sitemap.ts/robots.ts),
 * NEXT_PUBLIC_RIT_BASE_URL (used on the login/register OAuth buttons),
 * and a bare hardcoded 'https://rithub.dev' / 'https://ritgram.rithub.dev'
 * literal repeated across ~20 more files, plus one dead subdomain
 * (app.ritgram.rithub.dev — confirmed not live by curl) in the install
 * copy. Import RITGRAM_SITE_URL / RITHUB_ENGINE_URL from here instead of
 * re-reading env or re-typing either domain.
 */

/** Ritgram's own canonical site (this web app). */
export const RITGRAM_SITE_URL =
  process.env.NEXT_PUBLIC_SITE_URL || 'https://ritgram.rithub.dev'

/** The Rithub code-hosting engine's own site (OAuth, "View on Rithub" links). */
export const RITHUB_ENGINE_URL =
  process.env.NEXT_PUBLIC_RIT_BASE_URL || 'https://rithub.dev'

function hostOf(url: string): string {
  try {
    return new URL(url).host
  } catch {
    return url.replace(/^https?:\/\//, '')
  }
}

/** Ritgram's own host, no protocol — for display copy (e.g. "visit X in Safari"). */
export const RITGRAM_SITE_HOST = hostOf(RITGRAM_SITE_URL)

/** The Rithub engine's host, no protocol — for display copy and code samples. */
export const RITHUB_ENGINE_HOST = hostOf(RITHUB_ENGINE_URL)

export const RITGRAM_SUPPORT_EMAIL = `hello@${RITGRAM_SITE_HOST}`
export const RITGRAM_LEGAL_EMAIL = `legal@${RITGRAM_SITE_HOST}`

/**
 * Default Open Graph / Twitter card image (real designed card, uploaded
 * 2026-11-17, see `app/layout.tsx`'s comment for provenance). Any page that
 * doesn't have its own dedicated share image — including repo profile
 * pages, which have no per-repo image route — falls back to this one.
 */
export const RITGRAM_DEFAULT_OG_IMAGE = {
  url: 'https://assets.scribase.com/cards/ritgram-og-1200x630-1117b.png',
  width: 1200,
  height: 630,
}
