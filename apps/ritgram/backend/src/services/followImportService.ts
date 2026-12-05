/**
 * One-click "import your Bluesky/Mastodon follow graph" at signup — RIT
 * idea #3 (Jev score 2.25, "real activation gap: a new user's feed is
 * empty on day one") from "IDEAS 2026-12-04 (Jev-ranked) — Ritgram" in
 * plans/railyard.md.
 *
 * A brand-new Ritgram account has 0 follows, so its home feed falls back
 * to the generic discover tier (see `Feed.tsx`'s "Bluesky HomeFeedAPI
 * pattern" comment) until the user manually finds and follows people.
 * This closes that gap for the common case: the person already has a
 * social graph elsewhere (Bluesky or Mastodon), and some of the people in
 * it are also on Ritgram under the same handle.
 *
 * Both providers' follow lists are read from their real public APIs — no
 * OAuth, no app registration, no scraping:
 *   - Bluesky: the AT Protocol AppView's public `app.bsky.graph.getFollows`
 *     (https://docs.bsky.app/docs/api/app-bsky-graph-get-follows) needs no
 *     auth to read a public account's follows.
 *   - Mastodon: `GET /api/v1/accounts/lookup` + `GET /api/v1/accounts/:id/
 *     following` on the account's own instance; both are unauthenticated
 *     reads of public Mastodon API endpoints, unless the account hides its
 *     following list (Mastodon's own "hide network" privacy setting),
 *     which this fails closed on rather than guessing.
 *
 * Matching is deliberately conservative: a followed handle only becomes a
 * Ritgram follow when its local part (the bit before the platform's
 * domain) is an *exact*, case-insensitive match for a real Ritgram
 * username. No fuzzy matching, no bio/display-name heuristics — a false
 * negative just means one less auto-follow (recoverable: the user can
 * still follow manually); a false positive is a same-handle coincidence,
 * which is reversible with a single unfollow.
 */

import prisma from '../utils/prisma';
import logger from '../utils/logger';
import { followUser } from './followService';

export type FollowImportProvider = 'bluesky' | 'mastodon';

export interface FollowImportResult {
  provider: FollowImportProvider;
  handle: string;
  /** Real accounts read back from the provider's follow list (capped at MAX_CANDIDATES). */
  candidateCount: number;
  /** Candidates whose handle's local part matched a real Ritgram username. */
  matchedCount: number;
  /** Matches that were not already followed, and are now followed. */
  followedCount: number;
  /** Matches that the caller was already following. */
  alreadyFollowingCount: number;
  followedUsernames: string[];
}

export class FollowImportHandleInvalidError extends Error {
  constructor(message = 'Enter a valid handle.') {
    super(message);
    this.name = 'FollowImportHandleInvalidError';
  }
}

export class FollowImportHandleNotFoundError extends Error {
  constructor(provider: FollowImportProvider) {
    super(`Could not find that ${provider === 'bluesky' ? 'Bluesky' : 'Mastodon'} account.`);
    this.name = 'FollowImportHandleNotFoundError';
  }
}

export class FollowImportPrivateListError extends Error {
  constructor() {
    super('That account hides who it follows, so there is nothing to import.');
    this.name = 'FollowImportPrivateListError';
  }
}

export class FollowImportProviderUnreachableError extends Error {
  constructor(provider: FollowImportProvider) {
    super(`Could not reach ${provider === 'bluesky' ? 'Bluesky' : 'Mastodon'} right now. Try again shortly.`);
    this.name = 'FollowImportProviderUnreachableError';
  }
}

export const MAX_CANDIDATES = 200;
const PAGE_SIZE_BLUESKY = 100;
const PAGE_SIZE_MASTODON = 80;
const FETCH_TIMEOUT_MS = 8_000;
const BLUESKY_API_BASE = 'https://public.api.bsky.app';
// Handles that look like genuine subdomain words, not a person's local
// part, on a custom Bluesky domain -- never treated as a username candidate.
const GENERIC_DOMAIN_LABELS = new Set(['www', 'mail', 'blog', 'api', 'app', 'web', 'cdn']);

function withTimeout(): AbortSignal {
  return AbortSignal.timeout(FETCH_TIMEOUT_MS);
}

/** Strips a leading "@" and surrounding whitespace a person may paste in. */
function normalizeHandleInput(raw: string): string {
  return raw.trim().replace(/^@/, '');
}

// ---------------------------------------------------------------------------
// Bluesky
// ---------------------------------------------------------------------------

interface BlueskyFollowsResponse {
  follows?: Array<{ handle?: string }>;
  cursor?: string;
}

async function fetchBlueskyFollows(handle: string, max: number): Promise<string[]> {
  const handles: string[] = [];
  let cursor: string | undefined;

  for (let page = 0; handles.length < max; page += 1) {
    const url = new URL('/xrpc/app.bsky.graph.getFollows', BLUESKY_API_BASE);
    url.searchParams.set('actor', handle);
    url.searchParams.set('limit', String(PAGE_SIZE_BLUESKY));
    if (cursor) url.searchParams.set('cursor', cursor);

    let res: Response;
    try {
      res = await fetch(url, { signal: withTimeout() });
    } catch (error) {
      logger.warn('followImportService: bluesky fetch failed', { error: (error as Error).message });
      throw new FollowImportProviderUnreachableError('bluesky');
    }

    if (res.status === 400 || res.status === 404) {
      throw new FollowImportHandleNotFoundError('bluesky');
    }
    if (!res.ok) {
      throw new FollowImportProviderUnreachableError('bluesky');
    }

    const json = (await res.json()) as BlueskyFollowsResponse;
    for (const f of json.follows ?? []) {
      if (f.handle) handles.push(f.handle);
    }

    if (!json.cursor || !json.follows?.length || page >= 10) break;
    cursor = json.cursor;
  }

  return handles.slice(0, max);
}

/** The local part of a Bluesky handle, or null when it isn't a safe username candidate. */
function localPartFromBlueskyHandle(handle: string): string | null {
  const bskySocial = handle.match(/^([a-zA-Z0-9_-]+)\.bsky\.social$/i);
  if (bskySocial) return bskySocial[1].toLowerCase();

  // Custom-domain handle (e.g. "alice.example.com"): only the leftmost
  // label, and only when it isn't a generic subdomain word.
  const firstLabel = handle.split('.')[0]?.toLowerCase();
  if (firstLabel && /^[a-z0-9_-]+$/.test(firstLabel) && !GENERIC_DOMAIN_LABELS.has(firstLabel)) {
    return firstLabel;
  }
  return null;
}

// ---------------------------------------------------------------------------
// Mastodon
// ---------------------------------------------------------------------------

interface MastodonHandle {
  user: string;
  instance: string;
}

function parseMastodonHandle(raw: string): MastodonHandle | null {
  const at = raw.indexOf('@');
  if (at <= 0 || at === raw.length - 1) return null;
  const user = raw.slice(0, at);
  const instance = raw.slice(at + 1);
  if (!/^[a-zA-Z0-9_]+$/.test(user)) return null;
  if (!/^[a-zA-Z0-9.-]+\.[a-zA-Z]{2,}$/.test(instance)) return null;
  return { user, instance };
}

function parseNextLink(linkHeader: string | null): string | null {
  if (!linkHeader) return null;
  for (const part of linkHeader.split(',')) {
    const match = part.match(/<([^>]+)>;\s*rel="next"/);
    if (match) return match[1];
  }
  return null;
}

interface MastodonAccount {
  id?: string;
  acct?: string;
}

async function fetchMastodonFollows(parsed: MastodonHandle, max: number): Promise<string[]> {
  const base = `https://${parsed.instance}`;
  let lookupRes: Response;
  try {
    lookupRes = await fetch(`${base}/api/v1/accounts/lookup?acct=${encodeURIComponent(parsed.user)}`, {
      signal: withTimeout(),
    });
  } catch (error) {
    logger.warn('followImportService: mastodon lookup failed', { error: (error as Error).message });
    throw new FollowImportProviderUnreachableError('mastodon');
  }

  if (lookupRes.status === 404) throw new FollowImportHandleNotFoundError('mastodon');
  if (!lookupRes.ok) throw new FollowImportProviderUnreachableError('mastodon');

  const account = (await lookupRes.json()) as MastodonAccount;
  if (!account.id) throw new FollowImportHandleNotFoundError('mastodon');

  const handles: string[] = [];
  let nextUrl: string | null = `${base}/api/v1/accounts/${account.id}/following?limit=${PAGE_SIZE_MASTODON}`;

  for (let page = 0; nextUrl && handles.length < max && page < 10; page += 1) {
    let res: Response;
    try {
      res = await fetch(nextUrl, { signal: withTimeout() });
    } catch (error) {
      logger.warn('followImportService: mastodon following fetch failed', { error: (error as Error).message });
      throw new FollowImportProviderUnreachableError('mastodon');
    }

    if (res.status === 401 || res.status === 403) {
      throw new FollowImportPrivateListError();
    }
    if (!res.ok) throw new FollowImportProviderUnreachableError('mastodon');

    const list = (await res.json()) as MastodonAccount[];
    for (const acc of list) {
      if (!acc.acct) continue;
      handles.push(acc.acct.includes('@') ? acc.acct : `${acc.acct}@${parsed.instance}`);
    }

    nextUrl = parseNextLink(res.headers.get('link'));
  }

  return handles.slice(0, max);
}

function localPartFromMastodonHandle(handle: string): string | null {
  const at = handle.indexOf('@');
  const user = (at >= 0 ? handle.slice(0, at) : handle).toLowerCase();
  return /^[a-z0-9_]+$/.test(user) ? user : null;
}

// ---------------------------------------------------------------------------
// Orchestration
// ---------------------------------------------------------------------------

export async function importFollowGraph(
  currentUserId: string,
  currentUsername: string | null,
  provider: FollowImportProvider,
  rawHandle: string,
): Promise<FollowImportResult> {
  const handle = normalizeHandleInput(rawHandle);
  if (!handle) throw new FollowImportHandleInvalidError();

  let rawCandidates: string[];
  if (provider === 'bluesky') {
    if (!/^[a-zA-Z0-9.-]+\.[a-zA-Z]{2,}$/.test(handle)) {
      throw new FollowImportHandleInvalidError('Enter a Bluesky handle like "name.bsky.social".');
    }
    rawCandidates = await fetchBlueskyFollows(handle, MAX_CANDIDATES);
  } else {
    const parsed = parseMastodonHandle(handle);
    if (!parsed) {
      throw new FollowImportHandleInvalidError('Enter a Mastodon handle like "name@instance.social".');
    }
    rawCandidates = await fetchMastodonFollows(parsed, MAX_CANDIDATES);
  }

  const selfLower = currentUsername?.toLowerCase() ?? null;
  const localParts = new Set<string>();
  for (const raw of rawCandidates) {
    const local = provider === 'bluesky' ? localPartFromBlueskyHandle(raw) : localPartFromMastodonHandle(raw);
    if (local && local !== selfLower) localParts.add(local);
  }

  if (localParts.size === 0) {
    return {
      provider,
      handle,
      candidateCount: rawCandidates.length,
      matchedCount: 0,
      followedCount: 0,
      alreadyFollowingCount: 0,
      followedUsernames: [],
    };
  }

  const candidates = Array.from(localParts);
  const matches = await prisma.user.findMany({
    where: {
      id: { not: currentUserId },
      username: { not: null },
      OR: candidates.map((username) => ({ username: { equals: username, mode: 'insensitive' as const } })),
    },
    select: { id: true, username: true },
  });

  let followedCount = 0;
  let alreadyFollowingCount = 0;
  const followedUsernames: string[] = [];

  for (const match of matches) {
    try {
      const result = await followUser(currentUserId, match.id);
      if (result.created) {
        followedCount += 1;
        if (match.username) followedUsernames.push(match.username);
      } else {
        alreadyFollowingCount += 1;
      }
    } catch (error) {
      // Same-self / missing-account edge cases are already excluded above;
      // skip any other single-match failure rather than failing the whole
      // import for one bad row.
      logger.warn('followImportService: follow write failed for a match', {
        matchId: match.id,
        error: (error as Error).message,
      });
    }
  }

  return {
    provider,
    handle,
    candidateCount: rawCandidates.length,
    matchedCount: matches.length,
    followedCount,
    alreadyFollowingCount,
    followedUsernames,
  };
}
