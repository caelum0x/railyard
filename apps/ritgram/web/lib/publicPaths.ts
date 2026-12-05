// Routes that must stay fully usable for a signed-out (cookie-less) visitor.
//
// Shared by:
// - middleware.ts (server-side redirect gate)
// - services/api.ts (client-side 401 interceptor — without this, any
//   protected-but-optional API call made from a public page, e.g. /explore's
//   "recommended for you" calls, forced a hard `window.location.href =
//   '/login'` for anonymous visitors even though the page itself has no
//   client-side auth redirect and already degrades gracefully on failure)
//
// Keep this the single source of truth so the two can't drift out of sync.
export const PUBLIC_PATH_PREFIXES = [
  '/',
  '/login',
  '/register',
  '/forgot-password',
  '/reset-password',
  '/pricing',
  '/terms',
  '/privacy-policy',
  '/auth/github/callback',
  '/auth/google/callback',
  '/auth/rithub/callback',
  '/embed',
  '/docs',
  '/import-from-github',
  '/explore',
  '/projects-using',
]

export function isPublicPath(pathname: string): boolean {
  return PUBLIC_PATH_PREFIXES.some(
    (path) => pathname === path || (path !== '/' && pathname.startsWith(`${path}/`))
  )
}
