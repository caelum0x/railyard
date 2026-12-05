'use client'

/**
 * Icon-only share actions for the streak card (Apple design rule: icon
 * components, no text-heavy buttons). Tries the real Web Share API first
 * (native share sheet on iOS/Android/most desktop browsers); falls back to
 * copying the link when `navigator.share` isn't available (most desktop
 * browsers) or the user cancels/denies it.
 */

import { useState } from 'react'

interface StreakShareActionsProps {
  shareUrl: string
  shareTitle: string
}

const COLORS = {
  surface: 'var(--surface)',
  border: 'var(--border)',
  primary: 'var(--primary)',
  foreground: 'var(--foreground)',
  foregroundSecondary: 'var(--foreground-secondary)',
} as const

function ShareIcon() {
  return (
    <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
      <circle cx="18" cy="5" r="3" />
      <circle cx="6" cy="12" r="3" />
      <circle cx="18" cy="19" r="3" />
      <line x1="8.59" y1="13.51" x2="15.42" y2="17.49" />
      <line x1="15.41" y1="6.51" x2="8.59" y2="10.49" />
    </svg>
  )
}

function CopyIcon() {
  return (
    <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
      <rect x="9" y="9" width="13" height="13" rx="2" />
      <path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1" />
    </svg>
  )
}

function CheckIcon() {
  return (
    <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
      <polyline points="20 6 9 17 4 12" />
    </svg>
  )
}

const buttonStyle: React.CSSProperties = {
  display: 'inline-flex',
  alignItems: 'center',
  gap: 8,
  padding: '10px 16px',
  borderRadius: 10,
  border: `1px solid ${COLORS.border}`,
  background: COLORS.surface,
  color: COLORS.foreground,
  fontSize: 14,
  fontWeight: 600,
  cursor: 'pointer',
}

export function StreakShareActions({ shareUrl, shareTitle }: StreakShareActionsProps) {
  const [copied, setCopied] = useState(false)

  const handleShare = async (): Promise<void> => {
    if (typeof navigator !== 'undefined' && navigator.share) {
      try {
        await navigator.share({ title: shareTitle, url: shareUrl })
        return
      } catch {
        // User cancelled the native share sheet, or it isn't actually
        // wired up in this browser despite existing — fall through to
        // copy-link below rather than leaving the click silently dead.
      }
    }
    await handleCopy()
  }

  const handleCopy = async (): Promise<void> => {
    try {
      await navigator.clipboard.writeText(shareUrl)
      setCopied(true)
      setTimeout(() => setCopied(false), 2000)
    } catch {
      // Clipboard permission denied or unavailable — nothing more a
      // public, unauthenticated page can do about it.
    }
  }

  return (
    <div style={{ display: 'flex', gap: 10 }}>
      <button type="button" onClick={handleShare} style={buttonStyle} aria-label="Share streak">
        <span style={{ color: COLORS.primary, display: 'flex' }}>
          <ShareIcon />
        </span>
        Share
      </button>
      <button type="button" onClick={handleCopy} style={buttonStyle} aria-label="Copy link">
        <span style={{ color: copied ? COLORS.primary : COLORS.foregroundSecondary, display: 'flex' }}>
          {copied ? <CheckIcon /> : <CopyIcon />}
        </span>
        {copied ? 'Copied' : 'Copy link'}
      </button>
    </div>
  )
}
