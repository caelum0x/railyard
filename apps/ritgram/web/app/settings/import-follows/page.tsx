'use client'
import { useState, useEffect, type FormEvent } from 'react'
import { useAuthStore } from '@/store/authStore'
import { useRouter } from 'next/navigation'
import api from '@/services/api'
import { useToast } from '@/components/ui/toast'

type Provider = 'bluesky' | 'mastodon'

interface ImportResult {
  provider: Provider
  handle: string
  candidateCount: number
  matchedCount: number
  followedCount: number
  alreadyFollowingCount: number
  followedUsernames: string[]
}

const inputCls =
  'w-full px-4 py-3 bg-[var(--background)] border border-[var(--border)] rounded-lg text-[var(--foreground)] placeholder-[var(--foreground-secondary)] focus:outline-none focus:ring-2 focus:ring-[var(--primary)] transition-colors text-sm'

function providerPlaceholder(provider: Provider): string {
  return provider === 'bluesky' ? 'name.bsky.social' : 'name@instance.social'
}

export default function ImportFollowsPage() {
  const router = useRouter()
  const { isAuthenticated } = useAuthStore()
  const { showToast } = useToast()

  const [provider, setProvider] = useState<Provider>('bluesky')
  const [handle, setHandle] = useState('')
  const [submitting, setSubmitting] = useState(false)
  const [result, setResult] = useState<ImportResult | null>(null)

  useEffect(() => {
    if (!isAuthenticated) router.replace('/login')
  }, [isAuthenticated, router])

  if (!isAuthenticated) return null

  const handleSubmit = async (event: FormEvent) => {
    event.preventDefault()
    if (!handle.trim() || submitting) return

    setSubmitting(true)
    setResult(null)
    try {
      const response = await api.post('/v1/follow-import', { provider, handle: handle.trim() })
      const data = response.data.data as ImportResult
      setResult(data)
      if (data.followedCount > 0) {
        showToast(`Followed ${data.followedCount} account${data.followedCount === 1 ? '' : 's'} already on Ritgram`, 'success')
      } else {
        showToast('No matching Ritgram accounts found in that follow list', 'info')
      }
    } catch (error: unknown) {
      const axiosError = error as { response?: { data?: { error?: string } } }
      showToast(axiosError.response?.data?.error || 'Could not import follows', 'error')
    } finally {
      setSubmitting(false)
    }
  }

  return (
    <div className="max-w-2xl mx-auto py-8 px-4">
      <h1 className="text-3xl font-bold mb-2 text-[var(--foreground)]">Import follows</h1>
      <p className="text-sm text-[var(--foreground-secondary)] mb-8">
        Add people you already follow on Bluesky or Mastodon. Ritgram only follows an exact username match — nothing is posted or shared.
      </p>

      <form onSubmit={handleSubmit} className="p-6 bg-[var(--surface)] border border-[var(--border)] rounded-xl space-y-5">
        <div className="flex gap-2">
          {(['bluesky', 'mastodon'] as const).map((p) => (
            <button
              key={p}
              type="button"
              onClick={() => setProvider(p)}
              className={`flex-1 py-2.5 rounded-lg text-sm font-medium border transition-colors ${
                provider === p
                  ? 'bg-[var(--primary)] text-white border-[var(--primary)]'
                  : 'bg-[var(--background)] text-[var(--foreground)] border-[var(--border)] hover:bg-[var(--border)]'
              }`}
            >
              {p === 'bluesky' ? 'Bluesky' : 'Mastodon'}
            </button>
          ))}
        </div>

        <div>
          <label htmlFor="handle" className="block text-sm font-medium text-[var(--foreground)] mb-2">
            Your handle
          </label>
          <input
            id="handle"
            type="text"
            value={handle}
            onChange={(event) => setHandle(event.target.value)}
            placeholder={providerPlaceholder(provider)}
            className={inputCls}
            disabled={submitting}
          />
        </div>

        <button
          type="submit"
          disabled={submitting || !handle.trim()}
          className="w-full py-3 bg-[var(--primary)] text-white rounded-lg hover:opacity-90 font-semibold disabled:opacity-50 transition-opacity"
        >
          {submitting ? 'Importing…' : 'Import follows'}
        </button>
      </form>

      {result && (
        <div className="mt-6 p-6 bg-[var(--surface)] border border-[var(--border)] rounded-xl space-y-2">
          <p className="text-sm text-[var(--foreground)]">
            Checked {result.candidateCount} account{result.candidateCount === 1 ? '' : 's'} you follow on{' '}
            {result.provider === 'bluesky' ? 'Bluesky' : 'Mastodon'}.
          </p>
          <p className="text-sm text-[var(--foreground)]">
            {result.followedCount > 0
              ? `Followed ${result.followedCount} account${result.followedCount === 1 ? '' : 's'} already on Ritgram.`
              : 'None of them are on Ritgram yet under the same username.'}
          </p>
          {result.alreadyFollowingCount > 0 && (
            <p className="text-sm text-[var(--foreground-secondary)]">
              Already following {result.alreadyFollowingCount} of the matches.
            </p>
          )}
          {result.followedUsernames.length > 0 && (
            <p className="text-sm text-[var(--foreground-secondary)]">
              {result.followedUsernames.map((username) => `@${username}`).join(', ')}
            </p>
          )}
        </div>
      )}
    </div>
  )
}
