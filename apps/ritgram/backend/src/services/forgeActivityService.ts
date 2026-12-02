import prisma from '../utils/prisma';
import logger from '../utils/logger';
import { cache } from './redisService';
import {
  FORGE_KINDS,
  ForgeActivityItem,
  ForgeActivityType,
  ForgeKind,
  RIT_FORGE,
  forgeAdapterForUser,
  publicForgeAdapter,
} from '../forge';
import { GitHubEventType } from '@prisma/client';

/**
 * Forge-agnostic activity feed.
 *
 *   GitHub  → polled through the user's GitHub credential (Events API)
 *   the engine   → pushed by webhooks into RepositoryActivity (forge = RIT_FORGE),
 *             plus polled through /activities/feeds when the user connected Rithub
 *
 * Everything is merged into ForgeActivityItem[] sorted newest-first, de-duplicated
 * on (forge, id). Each source reports its own count/error so the UI can show
 * partial results instead of failing the whole feed.
 */

export type FeedSourceMode = 'polled' | 'webhook';

export interface FeedSourceReport {
  forge: ForgeKind;
  mode: FeedSourceMode;
  count: number;
  error?: string;
}

export interface MergedForgeFeed {
  items: ForgeActivityItem[];
  sources: FeedSourceReport[];
  page: number;
  perPage: number;
  hasMore: boolean;
}

export interface MergedForgeFeedOptions {
  page?: number;
  perPage?: number;
  /** Restrict to these forges (default: all). */
  forges?: ForgeKind[];
}

const POLL_CACHE_TTL = 5 * 60; // seconds
const WEBHOOK_WINDOW = 200; // max webhook rows pulled per query before merging

const EVENT_TYPE_TO_ACTIVITY: Record<GitHubEventType, ForgeActivityType> = {
  PUSH: 'push',
  PULL_REQUEST: 'pull_request',
  ISSUES: 'issue',
  RELEASE: 'release',
  STAR: 'star',
  FORK: 'fork',
  WATCH: 'watch',
  CREATE: 'create',
  DELETE: 'delete',
};

interface ActivityRow {
  id: string;
  forge: string;
  eventType: GitHubEventType;
  action: string | null;
  actorLogin: string;
  actorAvatar: string | null;
  actorUrl: string | null;
  title: string | null;
  body: string | null;
  url: string | null;
  ref: string | null;
  sha: string | null;
  metadata: unknown;
  occurredAt: Date;
  repository: { id: string; name: string; fullName: string; htmlUrl: string; forgeRepoId: string | null; isPrivate: boolean };
}

/** Map a webhook-pushed RepositoryActivity row to the shared feed item shape. */
export function activityRowToFeedItem(row: ActivityRow): ForgeActivityItem {
  const forge: ForgeKind = row.forge === RIT_FORGE ? RIT_FORGE : 'github';
  const meta = (row.metadata && typeof row.metadata === 'object' ? row.metadata : {}) as Record<string, unknown>;
  const commits = Array.isArray(meta.commits)
    ? (meta.commits as Array<Record<string, unknown>>).map((c) => ({
        sha: String(c.sha ?? ''),
        message: String(c.message ?? ''),
        author: String(c.author ?? 'unknown'),
        url: c.sha ? `${row.repository.htmlUrl}/commit/${String(c.sha)}` : row.repository.htmlUrl,
      }))
    : undefined;

  return {
    id: `wh:${row.id}`,
    forge,
    type: EVENT_TYPE_TO_ACTIVITY[row.eventType],
    actor: { login: row.actorLogin, avatarUrl: row.actorAvatar ?? '', url: row.actorUrl ?? '' },
    repository: {
      id: Number(row.repository.forgeRepoId ?? 0) || 0,
      name: row.repository.name,
      fullName: row.repository.fullName,
      url: row.repository.htmlUrl,
    },
    payload: {
      action: row.action ?? undefined,
      ref: row.ref ?? undefined,
      refType: typeof meta.refType === 'string' ? meta.refType : undefined,
      title: row.title ?? undefined,
      body: row.body ?? undefined,
      number: numberOrUndefined(meta.prNumber ?? meta.issueNumber),
      url: row.url ?? undefined,
      commits,
      size: numberOrUndefined(meta.commitCount),
      merged: typeof meta.merged === 'boolean' ? meta.merged : undefined,
      state: typeof meta.prState === 'string' ? meta.prState : typeof meta.issueState === 'string' ? meta.issueState : undefined,
      tagName: typeof meta.tagName === 'string' ? meta.tagName : undefined,
      prerelease: typeof meta.prerelease === 'boolean' ? meta.prerelease : undefined,
    },
    createdAt: row.occurredAt.toISOString(),
    isPublic: !row.repository.isPrivate,
  };
}

function numberOrUndefined(value: unknown): number | undefined {
  if (value === null || value === undefined) return undefined;
  const n = Number(value);
  return Number.isNaN(n) ? undefined : n;
}

/** Repositories in the user's network: followed, claimed, or starred. */
async function networkRepoIds(userId: string, forge: ForgeKind): Promise<string[]> {
  const [followed, claimed, starred] = await Promise.all([
    prisma.repositoryFollow.findMany({ where: { userId, repository: { forge } }, select: { repositoryId: true } }),
    prisma.repository.findMany({ where: { claimedBy: userId, forge }, select: { id: true } }),
    prisma.star.findMany({ where: { userId, repository: { forge } }, select: { repositoryId: true } }),
  ]);
  const ids = new Set<string>();
  followed.forEach((f) => ids.add(f.repositoryId));
  claimed.forEach((r) => ids.add(r.id));
  starred.forEach((s) => ids.add(s.repositoryId));
  return Array.from(ids);
}

/** Webhook-pushed events for a forge, scoped to the user's network repos. */
async function webhookSource(userId: string, forge: ForgeKind): Promise<{ items: ForgeActivityItem[]; report: FeedSourceReport }> {
  try {
    const repoIds = await networkRepoIds(userId, forge);
    if (repoIds.length === 0) return { items: [], report: { forge, mode: 'webhook', count: 0 } };
    const rows = await prisma.repositoryActivity.findMany({
      where: { forge, repositoryId: { in: repoIds } },
      orderBy: { occurredAt: 'desc' },
      take: WEBHOOK_WINDOW,
      include: {
        repository: { select: { id: true, name: true, fullName: true, htmlUrl: true, forgeRepoId: true, isPrivate: true } },
      },
    });
    const items = rows.map((r) => activityRowToFeedItem(r));
    return { items, report: { forge, mode: 'webhook', count: items.length } };
  } catch (error: unknown) {
    const message = error instanceof Error ? error.message : 'webhook source failed';
    logger.warn(`forgeActivity: ${forge} webhook source failed: ${message}`);
    return { items: [], report: { forge, mode: 'webhook', count: 0, error: message } };
  }
}

/** Polled events through the user's credential for that forge (skipped when not connected). */
async function polledSource(userId: string, forge: ForgeKind, perPage: number): Promise<{ items: ForgeActivityItem[]; report: FeedSourceReport } | null> {
  const adapter = await forgeAdapterForUser(userId, forge);
  if (!adapter) return null;

  const cacheKey = `forge-feed:${forge}:polled:${userId}:${perPage}`;
  const cached = (await cache.get(cacheKey)) as ForgeActivityItem[] | null;
  if (cached) return { items: cached, report: { forge, mode: 'polled', count: cached.length } };

  try {
    const [received, own] = await Promise.all([
      adapter.listReceivedEvents({ page: 1, perPage }).catch(() => [] as ForgeActivityItem[]),
      adapter.listAuthenticatedUserEvents({ page: 1, perPage }).catch(() => [] as ForgeActivityItem[]),
    ]);
    const items = dedupe([...received, ...own]);
    await cache.set(cacheKey, items, POLL_CACHE_TTL);
    return { items, report: { forge, mode: 'polled', count: items.length } };
  } catch (error: unknown) {
    const message = error instanceof Error ? error.message : 'poll failed';
    logger.warn(`forgeActivity: ${forge} polled source failed: ${message}`);
    return { items: [], report: { forge, mode: 'polled', count: 0, error: message } };
  }
}

function dedupe(items: ForgeActivityItem[]): ForgeActivityItem[] {
  const seen = new Set<string>();
  return items.filter((item) => {
    const key = `${item.forge}:${item.id}`;
    if (seen.has(key)) return false;
    seen.add(key);
    return true;
  });
}

function sortNewestFirst(items: ForgeActivityItem[]): ForgeActivityItem[] {
  return [...items].sort((a, b) => {
    const diff = new Date(b.createdAt).getTime() - new Date(a.createdAt).getTime();
    if (diff !== 0) return diff;
    return `${a.forge}:${a.id}` < `${b.forge}:${b.id}` ? 1 : -1;
  });
}

/**
 * The merged, forge-agnostic feed for a user.
 */
export async function getMergedForgeFeed(userId: string, options: MergedForgeFeedOptions = {}): Promise<MergedForgeFeed> {
  const page = Math.max(1, Math.floor(options.page ?? 1));
  const perPage = Math.min(50, Math.max(1, Math.floor(options.perPage ?? 20)));
  const forges = (options.forges && options.forges.length > 0 ? options.forges : FORGE_KINDS) as ReadonlyArray<ForgeKind>;

  const jobs: Promise<{ items: ForgeActivityItem[]; report: FeedSourceReport } | null>[] = [];
  for (const forge of forges) {
    // GitHub: polled only (its webhook rows would duplicate the Events API).
    // the engine: webhook rows always; polled too when the user connected Rithub.
    jobs.push(polledSource(userId, forge, Math.max(perPage, 30)));
    if (forge !== 'github') jobs.push(webhookSource(userId, forge));
  }

  const results = (await Promise.all(jobs)).filter((r): r is { items: ForgeActivityItem[]; report: FeedSourceReport } => r !== null);
  const merged = sortNewestFirst(dedupe(results.flatMap((r) => r.items)));
  const start = (page - 1) * perPage;
  const items = merged.slice(start, start + perPage);

  return {
    items,
    sources: results.map((r) => r.report),
    page,
    perPage,
    hasMore: merged.length > start + perPage,
  };
}

/**
 * Public activity for one repository on a given forge: polled events + any
 * webhook rows we already hold for it, merged.
 */
export async function getRepoForgeActivity(
  forge: ForgeKind,
  owner: string,
  name: string,
  options: { page?: number; perPage?: number } = {}
): Promise<MergedForgeFeed> {
  const page = Math.max(1, Math.floor(options.page ?? 1));
  const perPage = Math.min(50, Math.max(1, Math.floor(options.perPage ?? 20)));
  const fullName = `${owner}/${name}`;

  const polled = publicForgeAdapter(forge)
    .listRepoEvents(owner, name, { page: 1, perPage: Math.max(perPage, 30) })
    .then((items) => ({ items, report: { forge, mode: 'polled' as const, count: items.length } }))
    .catch((error: unknown) => ({
      items: [] as ForgeActivityItem[],
      report: { forge, mode: 'polled' as const, count: 0, error: error instanceof Error ? error.message : 'poll failed' },
    }));

  const webhook = prisma.repositoryActivity
    .findMany({
      where: { forge, repository: { fullName } },
      orderBy: { occurredAt: 'desc' },
      take: WEBHOOK_WINDOW,
      include: {
        repository: { select: { id: true, name: true, fullName: true, htmlUrl: true, forgeRepoId: true, isPrivate: true } },
      },
    })
    .then((rows) => {
      const items = rows.map((r) => activityRowToFeedItem(r));
      return { items, report: { forge, mode: 'webhook' as const, count: items.length } };
    })
    .catch((error: unknown) => ({
      items: [] as ForgeActivityItem[],
      report: { forge, mode: 'webhook' as const, count: 0, error: error instanceof Error ? error.message : 'query failed' },
    }));

  const results = await Promise.all([polled, webhook]);
  const merged = sortNewestFirst(dedupe(results.flatMap((r) => r.items)));
  const start = (page - 1) * perPage;
  return {
    items: merged.slice(start, start + perPage),
    sources: results.map((r) => r.report),
    page,
    perPage,
    hasMore: merged.length > start + perPage,
  };
}

/** Public activity performed by one user on a forge (polled). */
export async function getUserForgeActivity(
  forge: ForgeKind,
  login: string,
  options: { page?: number; perPage?: number } = {}
): Promise<ForgeActivityItem[]> {
  const page = Math.max(1, Math.floor(options.page ?? 1));
  const perPage = Math.min(50, Math.max(1, Math.floor(options.perPage ?? 30)));
  const cacheKey = `forge-feed:${forge}:user:${login}:${page}:${perPage}`;
  const cached = (await cache.get(cacheKey)) as ForgeActivityItem[] | null;
  if (cached) return cached;
  const items = await publicForgeAdapter(forge).listUserEvents(login, { page, perPage });
  await cache.set(cacheKey, items, POLL_CACHE_TTL);
  return items;
}

// ---------------------------------------------------------------------------
// Public, sitewide activity — real new repos + real repo events from public
// Rithub repos, with no viewer, no auth, no follow graph required.
// Built 2026-11-30 (RIT-RET) to fill the main feed for a brand-new signup who
// follows no one yet: every other source in this file (`getMergedForgeFeed`,
// `webhookSource`) returns nothing for that user, so the feed was empty on
// day one. No fake users or posts — every item here is a real repo/event
// pulled live from Rithub's own public API.
// ---------------------------------------------------------------------------

export type PublicSiteActivityKind = 'new_repo' | ForgeActivityType;

export interface PublicSiteActivityItem {
  id: string;
  kind: PublicSiteActivityKind;
  label: string;
  repository: { fullName: string; url: string; description: string | null; stars: number; language: string | null };
  actorLogin: string | null;
  createdAt: string;
}

export interface PublicSiteActivityFeed {
  items: PublicSiteActivityItem[];
  generatedAt: string;
}

const SITE_FEED_CACHE_TTL = 5 * 60; // seconds — real data, refreshed often but not on every request
const SITE_FEED_DISCOVERY_LIMIT = 15; // how many recently-updated public repos to look at
const SITE_FEED_EVENTS_PER_REPO = 4; // events polled per repo, keeps request count low
const SITE_FEED_NEW_REPO_WINDOW_MS = 14 * 24 * 60 * 60 * 1000; // "new repo" badge window

const ACTIVITY_LABELS: Record<ForgeActivityType, (fullName: string) => string> = {
  push: (f) => `New push to ${f}`,
  pull_request: (f) => `Pull request activity on ${f}`,
  issue: (f) => `Issue activity on ${f}`,
  issue_comment: (f) => `New comment on ${f}`,
  pr_review_comment: (f) => `New review comment on ${f}`,
  star: (f) => `${f} was starred`,
  fork: (f) => `${f} was forked`,
  release: (f) => `New release on ${f}`,
  create: (f) => `New branch or tag on ${f}`,
  delete: (f) => `Branch or tag deleted on ${f}`,
  watch: (f) => `New watcher on ${f}`,
};

function activityToSiteItem(item: ForgeActivityItem): PublicSiteActivityItem {
  return {
    id: `activity:${item.forge}:${item.id}`,
    kind: item.type,
    label: ACTIVITY_LABELS[item.type]?.(item.repository.fullName) ?? `Activity on ${item.repository.fullName}`,
    repository: {
      fullName: item.repository.fullName,
      url: item.repository.url,
      description: null,
      stars: 0,
      language: null,
    },
    actorLogin: item.actor.login || null,
    createdAt: item.createdAt,
  };
}

/**
 * Real, public, sitewide activity: the most recently updated public Rithub
 * repos, plus up to `SITE_FEED_EVENTS_PER_REPO` real events polled per repo
 * (push/release/star/fork/...). No auth, no viewer-specific data — safe to
 * cache and serve to any anonymous or brand-new visitor.
 */
export async function getPublicSiteActivity(limit = 20): Promise<PublicSiteActivityFeed> {
  const boundedLimit = Math.min(50, Math.max(1, Math.floor(limit)));
  const cacheKey = `forge-feed:${RIT_FORGE}:public-site-feed:${boundedLimit}`;
  const cached = (await cache.get(cacheKey)) as PublicSiteActivityFeed | null;
  if (cached) return cached;

  const adapter = publicForgeAdapter(RIT_FORGE);
  const recentRepos = await adapter
    .searchRepos('', { sort: 'updated', limit: SITE_FEED_DISCOVERY_LIMIT })
    .catch(() => []);

  const now = Date.now();
  const newRepoItems: PublicSiteActivityItem[] = recentRepos
    .filter((r) => r.createdAt && now - new Date(r.createdAt).getTime() < SITE_FEED_NEW_REPO_WINDOW_MS)
    .map((r) => ({
      id: `new-repo:${RIT_FORGE}:${r.fullName}`,
      kind: 'new_repo' as const,
      label: `New repo: ${r.fullName}`,
      repository: { fullName: r.fullName, url: r.htmlUrl, description: r.description, stars: r.stars, language: r.language },
      actorLogin: r.owner,
      createdAt: r.createdAt as string,
    }));

  const eventResults = await Promise.all(
    recentRepos
      .slice(0, 8)
      .map((r) =>
        adapter
          .listRepoEvents(r.owner, r.name, { perPage: SITE_FEED_EVENTS_PER_REPO })
          .catch(() => [] as ForgeActivityItem[])
      )
  );
  const activityItems = eventResults.flat().map(activityToSiteItem);

  const merged = sortSiteItemsNewestFirst(
    dedupeById([...newRepoItems, ...activityItems])
  ).slice(0, boundedLimit);

  const result: PublicSiteActivityFeed = { items: merged, generatedAt: new Date().toISOString() };
  await cache.set(cacheKey, result, SITE_FEED_CACHE_TTL);
  return result;
}

function dedupeById(items: PublicSiteActivityItem[]): PublicSiteActivityItem[] {
  const seen = new Set<string>();
  return items.filter((item) => {
    if (seen.has(item.id)) return false;
    seen.add(item.id);
    return true;
  });
}

function sortSiteItemsNewestFirst(items: PublicSiteActivityItem[]): PublicSiteActivityItem[] {
  return [...items].sort((a, b) => new Date(b.createdAt).getTime() - new Date(a.createdAt).getTime());
}
