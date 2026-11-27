import { NextRequest, NextResponse } from 'next/server'
import { RITGRAM_SITE_URL } from '@/lib/site-config'

/**
 * GET /badge/<user>.svg
 *
 * Embeddable backlink badge for a Ritgram profile — the Hashnode-style
 * "powered by" wedge: any user can drop
 *   [![Ritgram](https://ritgram.rithub.dev/badge/<user>.svg)](https://ritgram.rithub.dev/<user>)
 * into their own README/site and it renders a small two-segment SVG badge
 * that links back to their live profile here.
 *
 * Deliberately static and dependency-free: no auth, no database lookup, no
 * new npm packages. The username isn't verified against the backend before
 * rendering (same posture as shields.io-style badge generators) — anyone
 * can request a badge for any handle, earned or not, same as any other
 * public badge-image endpoint. Caching is safe because the SVG's content
 * depends only on the `user` path segment, nothing user-session-specific.
 */

const SITE_URL = RITGRAM_SITE_URL

const MAX_USER_LEN = 39 // matches the handle length cap used elsewhere in this app

function escapeXml(value: string): string {
  return value
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&apos;')
}

/** Rough monospace-ish character width in px at the badge's 11px font size. */
function textWidth(text: string): number {
  return Math.round(text.length * 6.7) + 20
}

function renderBadgeSvg(user: string, profileUrl: string): string {
  const label = 'ritgram'
  const value = `@${user}`
  const labelWidth = textWidth(label)
  const valueWidth = textWidth(value)
  const width = labelWidth + valueWidth
  const height = 20
  const safeLabel = escapeXml(label)
  const safeValue = escapeXml(value)
  const safeHref = escapeXml(profileUrl)
  const safeTitle = escapeXml(`${value} on Ritgram`)

  return `<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="${width}" height="${height}" role="img" aria-label="${safeTitle}">
  <title>${safeTitle}</title>
  <a xlink:href="${safeHref}" target="_blank" rel="noopener">
    <linearGradient id="smooth" x2="0" y2="100%">
      <stop offset="0" stop-color="#fff" stop-opacity=".1"/>
      <stop offset="1" stop-opacity=".1"/>
    </linearGradient>
    <clipPath id="round">
      <rect width="${width}" height="${height}" rx="3" fill="#fff"/>
    </clipPath>
    <g clip-path="url(#round)">
      <rect width="${labelWidth}" height="${height}" fill="#1a1a2e"/>
      <rect x="${labelWidth}" width="${valueWidth}" height="${height}" fill="#7c3aed"/>
      <rect width="${width}" height="${height}" fill="url(#smooth)"/>
    </g>
    <g fill="#fff" text-anchor="middle" font-family="Verdana,Geneva,DejaVu Sans,sans-serif" font-size="11">
      <text x="${labelWidth / 2}" y="14">${safeLabel}</text>
      <text x="${labelWidth + valueWidth / 2}" y="14">${safeValue}</text>
    </g>
  </a>
</svg>`
}

export async function GET(_req: NextRequest, { params }: { params: { user: string } }) {
  const raw = decodeURIComponent(params.user || '')
  const user = raw.replace(/\.svg$/i, '').trim()

  if (!user || user.length > MAX_USER_LEN || !/^[A-Za-z0-9_-]+$/.test(user)) {
    return NextResponse.json({ error: 'invalid or missing username' }, { status: 400 })
  }

  const profileUrl = `${SITE_URL}/${user}`
  const svg = renderBadgeSvg(user, profileUrl)

  return new NextResponse(svg, {
    status: 200,
    headers: {
      'Content-Type': 'image/svg+xml; charset=utf-8',
      'Cache-Control': 'public, max-age=3600, s-maxage=86400',
    },
  })
}
