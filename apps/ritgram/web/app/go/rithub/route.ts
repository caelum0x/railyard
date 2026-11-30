import { NextResponse } from 'next/server'
import { RITGRAM_SITE_URL, RITHUB_ENGINE_URL } from '@/lib/site-config'

/**
 * GET /go/rithub
 *
 * One-click "Open on Ritgram" entry point (RIT-RET, 2026-11-30). Any Rithub
 * surface, email, or external link can point here with zero setup on their
 * side: a plain <a href="https://ritgram.rithub.dev/go/rithub"> works from a
 * page, a plain-text email, or a QR code — no JS, no query params to get
 * right.
 *
 * Server-redirects straight into the same "Continue with Rithub" OAuth flow
 * the login page's button already uses (`handleRithubLogin` in
 * app/(auth)/login/page.tsx) — kept here as a stable, memorable, Ritgram-
 * owned URL instead of requiring every caller to reconstruct the Gitea
 * authorize URL (client_id, redirect_uri, scope) themselves.
 *
 * If the visitor already has a rithub.dev session, one click lands them on
 * Ritgram's onboarding/feed in a few seconds (verified live, see
 * plans/railyard.md RIT-RET entry). If not, Rithub's own login page is the
 * one extra step in between — unavoidable, that session lives on
 * rithub.dev, not here.
 */
const RITHUB_OAUTH_CLIENT_ID = process.env.NEXT_PUBLIC_GITEA_CLIENT_ID || ''

export function GET() {
  if (!RITHUB_OAUTH_CLIENT_ID) {
    // Misconfigured deploy (missing build-time env) — fail soft to the
    // regular login page rather than a broken OAuth redirect.
    return NextResponse.redirect(`${RITGRAM_SITE_URL}/login`)
  }

  const redirectUri = `${RITGRAM_SITE_URL}/auth/rithub/callback`
  const authorizeUrl =
    `${RITHUB_ENGINE_URL}/login/oauth/authorize` +
    `?client_id=${encodeURIComponent(RITHUB_OAUTH_CLIENT_ID)}` +
    `&redirect_uri=${encodeURIComponent(redirectUri)}` +
    `&response_type=code&scope=read:user,read:repository`

  return NextResponse.redirect(authorizeUrl)
}
