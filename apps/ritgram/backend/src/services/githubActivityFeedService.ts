import logger from '../utils/logger';
import prisma from '../utils/prisma';
import { cache } from './redisService';
import {
  ForgeActivityItem,
  ForgeActivityType,
  ForgeAdapter,
  ForgeCommit,
  ForgeIssue,
  ForgeKind,
  ForgePullRequest,
  ForgeRelease,
  GitHubForgeAdapter,
  RIT_FORGE,
  createForgeAdapter,
} from '../forge';
import { getForgeCredential } from './forgeConnectionService';

// Cache TTL in seconds
const CACHE_TTL = {
  USER_ACTIVITY: 5 * 60, // 5 minutes
  REPO_ACTIVITY: 5 * 60, // 5 minutes
  FEED_ACTIVITY: 5 * 60, // 5 minutes
};

// Rate limit tracking
interface RateLimitInfo {
  remaining: number;
  reset: Date;
  limit: number;
}

// Activity item types (shared with the forge layer)
export type ActivityType = ForgeActivityType;

// Formatted activity item for feed display — identical to the historical shape plus `forge`
export type FeedActivityItem = ForgeActivityItem;

interface DetailedRepoActivity {
  events: FeedActivityItem[];
  commits: ForgeCommit[];
  pullRequests: ForgePullRequest[];
  issues: ForgeIssue[];
  releases: ForgeRelease[];
}

const FORGE_LABEL: Record<ForgeKind, string> = { github: 'GitHub', [RIT_FORGE]: 'Rithub' };

/**
 * Polled activity feed over a ForgeAdapter.
 *
 * `new GitHubActivityFeedService(token?)` is GitHub-backed with the historical
 * cache keys and error strings; pass an adapter to point the same API at the engine.
 */
export class GitHubActivityFeedService {
  private readonly adapter: ForgeAdapter;
  private readonly keyPrefix: string;
  private rateLimitInfo: RateLimitInfo | null = null;

  constructor(accessToken?: string, adapter?: ForgeAdapter) {
    this.adapter =
      adapter ?? new GitHubForgeAdapter(accessToken || process.env.GITHUB_TOKEN || process.env.GITHUB_ACCESS_TOKEN);
    this.keyPrefix = this.adapter.forge;
  }

  get forge(): ForgeKind {
    return this.adapter.forge;
  }

  /**
   * Create a service instance for a specific user (GitHub, honoring the legacy token column)
   */
  static async forUser(userId: string, forge: ForgeKind = 'github'): Promise<GitHubActivityFeedService> {
    const cred = await getForgeCredential(userId, forge);
    if (forge === 'github') {
      return new GitHubActivityFeedService(cred?.accessToken || undefined);
    }
    return new GitHubActivityFeedService(
      undefined,
      createForgeAdapter({ forge, token: cred?.accessToken, baseUrl: cred?.baseUrl ?? undefined })
    );
  }

  /**
   * Get current user's activity feed
   */
  async getCurrentUserActivity(options: {
    page?: number;
    perPage?: number;
  } = {}): Promise<FeedActivityItem[]> {
    const { page = 1, perPage = 30 } = options;
    const cacheKey = `${this.keyPrefix}:activity:current:${page}:${perPage}`;

    try {
      // Try cache first
      const cached = await cache.get(cacheKey);
      if (cached) {
        return cached;
      }

      const formattedActivity = await this.adapter.listAuthenticatedUserEvents({ page, perPage });
      this.syncRateLimit();

      // Cache results
      await cache.set(cacheKey, formattedActivity, CACHE_TTL.USER_ACTIVITY);

      return formattedActivity;
    } catch (error: unknown) {
      logger.error('Failed to get current user activity:', error);
      throw this.handleError(error);
    }
  }

  /**
   * Get a specific user's public activity
   */
  async getUserActivity(
    username: string,
    options: {
      page?: number;
      perPage?: number;
    } = {}
  ): Promise<FeedActivityItem[]> {
    const { page = 1, perPage = 30 } = options;
    const cacheKey = `${this.keyPrefix}:activity:user:${username}:${page}:${perPage}`;

    try {
      // Try cache first
      const cached = await cache.get(cacheKey);
      if (cached) {
        return cached;
      }

      const formattedActivity = await this.adapter.listUserEvents(username, { page, perPage });
      this.syncRateLimit();

      // Cache results
      await cache.set(cacheKey, formattedActivity, CACHE_TTL.USER_ACTIVITY);

      return formattedActivity;
    } catch (error: unknown) {
      logger.error(`Failed to get activity for user ${username}:`, error);
      throw this.handleError(error);
    }
  }

  /**
   * Get repository activity feed
   */
  async getRepositoryActivity(
    owner: string,
    repo: string,
    options: {
      page?: number;
      perPage?: number;
    } = {}
  ): Promise<FeedActivityItem[]> {
    const { page = 1, perPage = 30 } = options;
    const cacheKey = `${this.keyPrefix}:activity:repo:${owner}/${repo}:${page}:${perPage}`;

    try {
      // Try cache first
      const cached = await cache.get(cacheKey);
      if (cached) {
        return cached;
      }

      const formattedActivity = await this.adapter.listRepoEvents(owner, repo, { page, perPage });
      this.syncRateLimit();

      // Cache results
      await cache.set(cacheKey, formattedActivity, CACHE_TTL.REPO_ACTIVITY);

      return formattedActivity;
    } catch (error: unknown) {
      logger.error(`Failed to get activity for repo ${owner}/${repo}:`, error);
      throw this.handleError(error);
    }
  }

  /**
   * Get activity feed from followed repositories (only those on this adapter's forge)
   */
  async getFollowedRepositoriesActivity(
    userId: string,
    options: {
      page?: number;
      perPage?: number;
    } = {}
  ): Promise<FeedActivityItem[]> {
    const { page = 1, perPage = 30 } = options;
    const cacheKey = `${this.keyPrefix}:activity:followed:${userId}:${page}:${perPage}`;

    try {
      // Try cache first
      const cached = await cache.get(cacheKey);
      if (cached) {
        return cached;
      }

      // Get user's followed repositories from database
      const follows = await prisma.repositoryFollow.findMany({
        where: { userId, repository: { forge: this.adapter.forge } },
        include: {
          repository: {
            select: { owner: true, name: true },
          },
        },
        take: 10, // Limit to avoid too many API calls
      });

      if (follows.length === 0) {
        return [];
      }

      // Fetch activity for each followed repository (in parallel, limited)
      const activityPromises = follows.map(async (follow) => {
        try {
          const items = await this.adapter.listRepoEvents(follow.repository.owner, follow.repository.name, {
            perPage: Math.ceil(perPage / follows.length),
            page: 1,
          });
          this.syncRateLimit();
          return items;
        } catch (error) {
          logger.warn(`Failed to get activity for ${follow.repository.owner}/${follow.repository.name}`);
          return [];
        }
      });

      const allActivity = await Promise.all(activityPromises);

      // Merge and sort by date
      const mergedActivity = allActivity
        .flat()
        .sort((a, b) => new Date(b.createdAt).getTime() - new Date(a.createdAt).getTime())
        .slice(0, perPage);

      // Cache results
      await cache.set(cacheKey, mergedActivity, CACHE_TTL.FEED_ACTIVITY);

      return mergedActivity;
    } catch (error: unknown) {
      logger.error('Failed to get followed repositories activity:', error);
      throw this.handleError(error);
    }
  }

  /**
   * Get received events (activity from users you follow)
   */
  async getReceivedActivity(options: {
    page?: number;
    perPage?: number;
  } = {}): Promise<FeedActivityItem[]> {
    const { page = 1, perPage = 30 } = options;
    const username = await this.getAuthenticatedUsername();
    const cacheKey = `${this.keyPrefix}:activity:received:${username}:${page}:${perPage}`;

    try {
      // Try cache first
      const cached = await cache.get(cacheKey);
      if (cached) {
        return cached;
      }

      const formattedActivity = await this.adapter.listReceivedEvents({ page, perPage });
      this.syncRateLimit();

      // Cache results
      await cache.set(cacheKey, formattedActivity, CACHE_TTL.FEED_ACTIVITY);

      return formattedActivity;
    } catch (error: unknown) {
      logger.error('Failed to get received activity:', error);
      throw this.handleError(error);
    }
  }

  /**
   * Get combined activity feed (own activity + followed repos + received)
   */
  async getCombinedActivityFeed(
    userId: string,
    options: {
      page?: number;
      perPage?: number;
      includeOwn?: boolean;
      includeFollowed?: boolean;
      includeReceived?: boolean;
    } = {}
  ): Promise<FeedActivityItem[]> {
    const {
      page = 1,
      perPage = 30,
      includeOwn = true,
      includeFollowed = true,
      includeReceived = true
    } = options;
    const cacheKey = `${this.keyPrefix}:activity:combined:${userId}:${page}:${perPage}:${includeOwn}:${includeFollowed}:${includeReceived}`;

    try {
      // Try cache first
      const cached = await cache.get(cacheKey);
      if (cached) {
        return cached;
      }

      const activityPromises: Promise<FeedActivityItem[]>[] = [];

      if (includeOwn) {
        activityPromises.push(
          this.getCurrentUserActivity({ page: 1, perPage: 15 }).catch(() => [])
        );
      }

      if (includeFollowed) {
        activityPromises.push(
          this.getFollowedRepositoriesActivity(userId, { page: 1, perPage: 15 }).catch(() => [])
        );
      }

      if (includeReceived) {
        activityPromises.push(
          this.getReceivedActivity({ page: 1, perPage: 15 }).catch(() => [])
        );
      }

      const allActivity = await Promise.all(activityPromises);

      // Merge, deduplicate, and sort
      const seenIds = new Set<string>();
      const mergedActivity = allActivity
        .flat()
        .filter(item => {
          if (seenIds.has(item.id)) return false;
          seenIds.add(item.id);
          return true;
        })
        .sort((a, b) => new Date(b.createdAt).getTime() - new Date(a.createdAt).getTime())
        .slice((page - 1) * perPage, page * perPage);

      // Cache results
      await cache.set(cacheKey, mergedActivity, CACHE_TTL.FEED_ACTIVITY);

      return mergedActivity;
    } catch (error: unknown) {
      logger.error('Failed to get combined activity feed:', error);
      throw this.handleError(error);
    }
  }

  /**
   * Get repository-specific activity with more details
   */
  async getDetailedRepoActivity(
    owner: string,
    repo: string,
    options: {
      page?: number;
      perPage?: number;
      includeCommits?: boolean;
      includePRs?: boolean;
      includeIssues?: boolean;
      includeReleases?: boolean;
    } = {}
  ): Promise<DetailedRepoActivity> {
    const {
      page = 1,
      perPage = 30,
      includeCommits = true,
      includePRs = true,
      includeIssues = true,
      includeReleases = true,
    } = options;
    const cacheKey = `${this.keyPrefix}:activity:detailed:${owner}/${repo}:${page}:${perPage}`;

    try {
      // Try cache first
      const cached = await cache.get(cacheKey);
      if (cached) {
        return cached;
      }

      const [events, commits, prs, issues, releases] = await Promise.all([
        // Repository events
        this.adapter.listRepoEvents(owner, repo, { perPage, page }).catch(() => [] as FeedActivityItem[]),

        // Recent commits
        includeCommits
          ? this.adapter.listCommits(owner, repo, { perPage: 10, page: 1 }).catch(() => [] as ForgeCommit[])
          : Promise.resolve([] as ForgeCommit[]),

        // Recent pull requests
        includePRs
          ? this.adapter.listPullRequests(owner, repo, { perPage: 10, page: 1 }).catch(() => [] as ForgePullRequest[])
          : Promise.resolve([] as ForgePullRequest[]),

        // Recent issues
        includeIssues
          ? this.adapter.listIssues(owner, repo, { perPage: 10, page: 1 }).catch(() => [] as ForgeIssue[])
          : Promise.resolve([] as ForgeIssue[]),

        // Recent releases
        includeReleases
          ? this.adapter.listReleases(owner, repo, { perPage: 5, page: 1 }).catch(() => [] as ForgeRelease[])
          : Promise.resolve([] as ForgeRelease[]),
      ]);

      const result = {
        events,
        commits,
        pullRequests: prs,
        issues,
        releases,
      };

      // Cache results
      await cache.set(cacheKey, result, CACHE_TTL.REPO_ACTIVITY);

      return result;
    } catch (error: unknown) {
      logger.error(`Failed to get detailed activity for ${owner}/${repo}:`, error);
      throw this.handleError(error);
    }
  }

  /**
   * Get rate limit status
   */
  async getRateLimitStatus(): Promise<RateLimitInfo> {
    try {
      return await this.adapter.getRateLimit();
    } catch (error: unknown) {
      logger.error('Failed to get rate limit:', error);
      throw this.handleError(error);
    }
  }

  /**
   * Get cached rate limit info (from last request)
   */
  getCachedRateLimitInfo(): RateLimitInfo | null {
    return this.rateLimitInfo;
  }

  /**
   * Clear activity cache for a user
   */
  async clearUserCache(userId: string): Promise<void> {
    try {
      await cache.clear(`${this.keyPrefix}:activity:*:${userId}:*`);
      logger.info(`Cleared activity cache for user ${userId}`);
    } catch (error) {
      logger.error('Failed to clear user cache:', error);
    }
  }

  /**
   * Clear activity cache for a repository
   */
  async clearRepoCache(owner: string, repo: string): Promise<void> {
    try {
      await cache.clear(`${this.keyPrefix}:activity:*:${owner}/${repo}:*`);
      logger.info(`Cleared activity cache for repo ${owner}/${repo}`);
    } catch (error) {
      logger.error('Failed to clear repo cache:', error);
    }
  }

  // Private helper methods

  private async getAuthenticatedUsername(): Promise<string> {
    return (await this.adapter.getAuthenticatedUser()).login;
  }

  private syncRateLimit(): void {
    const latest = this.adapter.getLastRateLimit();
    if (!latest) return;
    this.rateLimitInfo = latest;

    // Log warning if rate limit is low
    if (this.rateLimitInfo.remaining < 100) {
      logger.warn(`${FORGE_LABEL[this.adapter.forge]} API rate limit low: ${this.rateLimitInfo.remaining} remaining`);
    }
  }

  private handleError(error: unknown): Error {
    const label = FORGE_LABEL[this.adapter.forge];
    const statusError = error as { status?: number; message?: string };
    if (statusError.status === 401) {
      return new Error(`${label} authentication failed. Please reconnect your ${label} account.`);
    }
    if (statusError.status === 403) {
      if (this.rateLimitInfo && this.rateLimitInfo.remaining === 0) {
        const resetTime = this.rateLimitInfo.reset.toISOString();
        return new Error(`${label} API rate limit exceeded. Resets at ${resetTime}`);
      }
      return new Error(`${label} API access forbidden. Check your permissions.`);
    }
    if (statusError.status === 404) {
      return new Error(`${label} resource not found.`);
    }
    return new Error(statusError.message || `Failed to fetch ${label} activity`);
  }
}

// Export factory function for easy use
export async function createActivityFeedService(userId?: string, forge: ForgeKind = 'github'): Promise<GitHubActivityFeedService> {
  if (userId) {
    return GitHubActivityFeedService.forUser(userId, forge);
  }
  return forge === 'github'
    ? new GitHubActivityFeedService()
    : new GitHubActivityFeedService(undefined, createForgeAdapter({ forge }));
}

// Export singleton for public endpoints
export const publicActivityFeedService = new GitHubActivityFeedService();
