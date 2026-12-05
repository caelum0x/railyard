/**
 * Pure builder for the streak-card image tree, used by `route.tsx`'s
 * `ImageResponse`. Kept in its own file (no `next/server` imports) so it can
 * be unit-run with plain `tsx`/`node` against realistic data, independent of
 * the Next.js route-handler runtime — see the verification note in
 * `route.tsx` for how that was checked before deploy.
 *
 * Colors are the literal hex values from `app/globals.css`'s Apple-design
 * token set (satori/`next/og` cannot read CSS custom properties, so these
 * are the same values inlined, not a second palette): near-black background,
 * one accent (#0071E3, Apple blue — the app's real `--primary`), no
 * gradients, no emoji.
 */

export const CARD_WIDTH = 1200
export const CARD_HEIGHT = 630

const COLORS = {
  background: '#000000',
  surface: '#1C1C1E',
  border: '#38383A',
  foreground: '#F5F5F7',
  foregroundSecondary: '#98989D',
  primary: '#0071E3',
} as const

export interface StreakCardStats {
  currentStreak: number
  longestStreak: number
  totalContributions: number
}

export interface StreakCardProfile {
  username: string
  displayName: string
  avatarUrl: string | null
}

export interface StreakCardInput {
  profile: StreakCardProfile
  stats: StreakCardStats
  siteHost: string
}

/** "1 day" / "4 days" — no jargon, plain English. */
export function formatDays(n: number): string {
  return `${n} ${n === 1 ? 'day' : 'days'}`
}

/** "1 contribution" / "128 contributions", comma-grouped for readability. */
export function formatContributions(n: number): string {
  const grouped = n.toLocaleString('en-US')
  return `${grouped} ${n === 1 ? 'contribution' : 'contributions'}`
}

function FlameIcon() {
  return (
    <svg
      width="72"
      height="72"
      viewBox="0 0 24 24"
      fill="none"
      stroke={COLORS.primary}
      strokeWidth="1.6"
      strokeLinecap="round"
      strokeLinejoin="round"
    >
      <path d="M8.5 14.5A2.5 2.5 0 0 0 11 12c0-1.38-.5-2-1-3-1.072-2.143-.224-4.054 2-6 .5 2.5 2 4.9 4 6.5 2 1.6 3 3.5 3 5.5a7 7 0 1 1-14 0c0-1.153.433-2.294 1-3a2.5 2.5 0 0 0 2.5 2.5z" />
    </svg>
  )
}

function BrandMark() {
  return (
    <div
      style={{
        display: 'flex',
        width: 36,
        height: 36,
        borderRadius: 9,
        backgroundColor: COLORS.primary,
        alignItems: 'center',
        justifyContent: 'center',
      }}
    >
      <div style={{ display: 'flex', flexDirection: 'column', gap: 3 }}>
        <div style={{ width: 16, height: 5, borderRadius: 2, backgroundColor: '#fff' }} />
        <div style={{ width: 11, height: 5, borderRadius: 2, backgroundColor: '#fff' }} />
      </div>
    </div>
  )
}

function Avatar({ profile }: { profile: StreakCardProfile }) {
  const size = 84
  if (profile.avatarUrl) {
    // satori fetches absolute image URLs itself during render.
    // eslint-disable-next-line @next/next/no-img-element
    return (
      <img
        src={profile.avatarUrl}
        width={size}
        height={size}
        style={{ borderRadius: size / 2, objectFit: 'cover' }}
      />
    )
  }
  const initial = (profile.displayName || profile.username || '?').charAt(0).toUpperCase()
  return (
    <div
      style={{
        display: 'flex',
        width: size,
        height: size,
        borderRadius: size / 2,
        backgroundColor: COLORS.surface,
        border: `2px solid ${COLORS.border}`,
        alignItems: 'center',
        justifyContent: 'center',
        fontSize: 36,
        fontWeight: 700,
        color: COLORS.primary,
      }}
    >
      {initial}
    </div>
  )
}

function StatTile({ value, label }: { value: string; label: string }) {
  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
      <div style={{ fontSize: 36, fontWeight: 700, color: COLORS.foreground }}>{value}</div>
      <div style={{ fontSize: 15, color: COLORS.foregroundSecondary }}>{label}</div>
    </div>
  )
}

/**
 * Builds the full 1200x630 streak-card element tree. Pure function of its
 * input — no fetching, no I/O — so `route.tsx` stays the only place that
 * touches the network, and this tree can be rendered from a plain script
 * with mock data for visual QA.
 */
export function buildStreakCardElement(input: StreakCardInput) {
  const { profile, stats, siteHost } = input

  return (
    <div
      style={{
        display: 'flex',
        flexDirection: 'column',
        width: CARD_WIDTH,
        height: CARD_HEIGHT,
        backgroundColor: COLORS.background,
        padding: '56px 64px',
        fontFamily: 'sans-serif',
      }}
    >
      {/* Header: brand mark + domain, right-aligned user identity */}
      <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between' }}>
        <div style={{ display: 'flex', alignItems: 'center', gap: 12 }}>
          <BrandMark />
          <div style={{ fontSize: 17, color: COLORS.foregroundSecondary }}>{siteHost}</div>
        </div>
        <div style={{ display: 'flex', alignItems: 'center', gap: 14 }}>
          <Avatar profile={profile} />
          <div style={{ display: 'flex', flexDirection: 'column' }}>
            <div style={{ fontSize: 22, fontWeight: 700, color: COLORS.foreground }}>
              {profile.displayName}
            </div>
            <div style={{ fontSize: 16, color: COLORS.foregroundSecondary }}>
              {`@${profile.username}`}
            </div>
          </div>
        </div>
      </div>

      {/* Hero: current streak */}
      <div style={{ display: 'flex', alignItems: 'center', gap: 24, marginTop: 56 }}>
        <FlameIcon />
        <div style={{ display: 'flex', flexDirection: 'column' }}>
          <div style={{ fontSize: 140, fontWeight: 800, color: COLORS.foreground, lineHeight: 1 }}>
            {/* String(), not the raw number: satori/@vercel/og's child-count
                check (verified empirically, 2026-12-05) treats a lone
                non-zero numeric child as more than one child node and
                throws "Expected <div> to have explicit display: flex" —
                0 alone rendered fine, every other number didn't. */}
            {String(stats.currentStreak)}
          </div>
          <div style={{ fontSize: 26, color: COLORS.foregroundSecondary, marginTop: 4 }}>
            day streak
          </div>
        </div>
      </div>

      {/* Divider */}
      <div
        style={{
          display: 'flex',
          height: 1,
          backgroundColor: COLORS.border,
          marginTop: 48,
          marginBottom: 32,
        }}
      />

      {/* Footer stats row */}
      <div style={{ display: 'flex', gap: 64 }}>
        <StatTile value={formatDays(stats.longestStreak)} label="Longest streak" />
        <StatTile value={formatContributions(stats.totalContributions)} label="Last 365 days" />
      </div>
    </div>
  )
}
