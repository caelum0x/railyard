/**
 * The Rithub mark — used on the "Sign in with Rithub" OAuth2 button (login,
 * register). Rithub is our own self-hosted forge (Gitea under the hood, see
 * lib/forge.ts); this is a plain monochrome git-fork glyph, not a borrowed
 * third-party logo, so it stays in the single site accent color like any
 * other UI icon (plans/gtm/APPLE-DESIGN-RULES-2026-11-17.md).
 */
export function RithubMark({ className = 'w-5 h-5' }: { className?: string }) {
  return (
    <svg className={className} fill="none" stroke="currentColor" viewBox="0 0 24 24" aria-hidden="true">
      <circle cx="6" cy="5" r="2.25" strokeWidth={2} />
      <circle cx="6" cy="19" r="2.25" strokeWidth={2} />
      <circle cx="18" cy="12" r="2.25" strokeWidth={2} />
      <path strokeLinecap="round" strokeWidth={2} d="M6 7.25V16.75M6 10a6 6 0 006 6h3.5" />
    </svg>
  )
}
