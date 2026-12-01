import prisma from '../utils/prisma';
import logger from '../utils/logger';
import redisClient from './redisService';
import { ForgeAdapter, ForgeKind, ForgeRepo, GitHubForgeAdapter, createForgeAdapter } from '../forge';

const GITHUB_TOKEN = process.env.GITHUB_TOKEN || process.env.GITHUB_ACCESS_TOKEN;
const CACHE_TTL = {
    TRENDING: 6 * 60 * 60, // 6 hours
    REPOSITORY: 24 * 60 * 60, // 24 hours
    SEARCH: 1 * 60 * 60, // 1 hour
};

/** Parse an "owner/repo" string into its parts, validating the shape. */
function parseRepoFullName(fullName: string): { owner: string; repo: string } {
    const trimmed = (fullName || '').trim().replace(/\.git$/i, '');
    const parts = trimmed.split('/').filter(Boolean);
    if (parts.length !== 2) {
        throw new Error(`Invalid repository full name: "${fullName}". Expected "owner/repo".`);
    }
    return { owner: parts[0], repo: parts[1] };
}

/** Strip a leading "@" and surrounding whitespace from a username. */
function normalizeUsername(username: string): string {
    const normalized = (username || '').trim().replace(/^@/, '');
    if (!normalized) {
        throw new Error('A GitHub username is required.');
    }
    return normalized;
}

/** Repo shape this service has always returned (numeric id, flat fields). */
export interface ServiceRepo {
    id: number;
    owner: string;
    name: string;
    fullName: string;
    description: string | null;
    stars: number;
    forks: number;
    watchers: number;
    openIssues?: number;
    language: string | null;
    topics: string[];
    avatarUrl: string;
    htmlUrl: string;
    forge?: ForgeKind;
}

function toServiceRepo(r: ForgeRepo, withOpenIssues: boolean): ServiceRepo {
    const base: ServiceRepo = {
        id: Number(r.id),
        owner: r.owner,
        name: r.name,
        fullName: r.fullName,
        description: r.description,
        stars: r.stars,
        forks: r.forks,
        watchers: r.watchers,
        language: r.language,
        topics: r.topics,
        avatarUrl: r.avatarUrl,
        htmlUrl: r.htmlUrl,
    };
    const withIssues = withOpenIssues ? { ...base, openIssues: r.openIssues } : base;
    // GitHub output stays exactly as before; other forges are tagged.
    return r.forge === 'github' ? withIssues : { ...withIssues, forge: r.forge };
}

/**
 * Repository/social service over a ForgeAdapter.
 *
 * Default construction (`new GitHubService(token?)`) is GitHub-backed and keeps
 * the historical behavior, cache keys and error strings. Pass an adapter (or use
 * `forgeService()`) to get the same API against the engine.
 */
export class GitHubService {
    private readonly adapter: ForgeAdapter;
    private redis: any;
    /** The per-user OAuth token, when this instance was built for a user. */
    private readonly userAccessToken?: string;
    private readonly keyPrefix: string;

    constructor(accessToken?: string, adapter?: ForgeAdapter) {
        this.userAccessToken = accessToken;
        this.adapter = adapter ?? new GitHubForgeAdapter(accessToken || GITHUB_TOKEN);
        this.keyPrefix = this.adapter.forge === 'github' ? 'github' : this.adapter.forge;
        this.initRedis();
    }

    get forge(): ForgeKind {
        return this.adapter.forge;
    }

    private async initRedis() {
        try {
            this.redis = redisClient;
        } catch (error) {
            logger.warn('Redis not available for GitHub caching');
        }
    }

    /**
     * Fetch trending repositories from the forge
     */
    async fetchTrendingRepos(
        period: 'daily' | 'weekly' | 'monthly' = 'daily',
        language?: string,
        limit: number = 25
    ) {
        const cacheKey = `${this.keyPrefix}:trending:${period}:${language || 'all'}`;

        // Try cache first
        if (this.redis) {
            const cached = await this.redis.get(cacheKey);
            if (cached) {
                return JSON.parse(cached);
            }
        }

        try {
            // Calculate date range for trending
            const since = this.getTrendingDate(period);

            // GitHub understands the created:> qualifier; the engine has no such grammar,
            // so there we rank the most recently updated repos by stars instead.
            const results =
                this.adapter.forge === 'github'
                    ? await this.adapter.searchRepos(`created:>${since}`, { language, sort: 'stars', limit })
                    : await this.adapter.searchRepos('', { language, sort: 'updated', limit });

            const repos = results.map((r) => toServiceRepo(r, true));

            // Cache results
            if (this.redis) {
                await this.redis.setex(cacheKey, CACHE_TTL.TRENDING, JSON.stringify(repos));
            }

            return repos;
        } catch (error: any) {
            logger.error('Failed to fetch trending repos:', error);
            throw new Error('Failed to fetch trending repositories');
        }
    }

    /**
     * Search repositories with filters
     */
    async searchRepositories(
        query: string,
        options: {
            language?: string;
            topics?: string[];
            minStars?: number;
            sort?: 'stars' | 'forks' | 'updated';
            limit?: number;
        } = {}
    ) {
        try {
            const results = await this.adapter.searchRepos(query, options);
            return results.map((r) => toServiceRepo(r, true));
        } catch (error: any) {
            logger.error('Failed to search repositories:', error);
            throw new Error('Failed to search repositories');
        }
    }

    /**
     * Get repository details
     */
    async getRepositoryDetails(owner: string, repo: string) {
        const cacheKey = `${this.keyPrefix}:repo:${owner}/${repo}`;

        // Try cache first
        if (this.redis) {
            const cached = await this.redis.get(cacheKey);
            if (cached) {
                return JSON.parse(cached);
            }
        }

        try {
            const data = await this.adapter.getRepo(owner, repo);
            const repoData = toServiceRepo(data, true);

            // Cache results
            if (this.redis) {
                await this.redis.setex(cacheKey, CACHE_TTL.REPOSITORY, JSON.stringify(repoData));
            }

            return repoData;
        } catch (error: any) {
            logger.error(`Failed to get repository ${owner}/${repo}:`, error);
            throw new Error('Failed to get repository details');
        }
    }

    /**
     * Get the per-language byte breakdown for a repository.
     * Returns a map of language name -> bytes, as reported by the forge.
     */
    async getRepositoryLanguages(owner: string, repo: string): Promise<Record<string, number>> {
        const cacheKey = `${this.keyPrefix}:languages:${owner}/${repo}`;

        if (this.redis) {
            const cached = await this.redis.get(cacheKey);
            if (cached) {
                return JSON.parse(cached);
            }
        }

        const data = await this.adapter.getRepoLanguages(owner, repo);

        if (this.redis) {
            await this.redis.setex(cacheKey, CACHE_TTL.REPOSITORY, JSON.stringify(data));
        }

        return data;
    }

    /**
     * Get repositories by language
     */
    async getRepositoriesByLanguage(language: string, limit: number = 30) {
        try {
            const results =
                this.adapter.forge === 'github'
                    ? await this.adapter.searchRepos(`language:${language}`, { sort: 'stars', limit })
                    : await this.adapter.searchRepos('', { language, sort: 'stars', limit });
            return results.map((r) => toServiceRepo(r, false));
        } catch (error: any) {
            logger.error(`Failed to get repositories for language ${language}:`, error);
            throw new Error('Failed to get repositories by language');
        }
    }

    /**
     * Get repositories by topic
     */
    async getRepositoriesByTopic(topic: string, limit: number = 30) {
        try {
            const results =
                this.adapter.forge === 'github'
                    ? await this.adapter.searchRepos(`topic:${topic}`, { sort: 'stars', limit })
                    : await this.adapter.searchRepos('', { topics: [topic], sort: 'stars', limit });
            return results.map((r) => toServiceRepo(r, false));
        } catch (error: any) {
            logger.error(`Failed to get repositories for topic ${topic}:`, error);
            throw new Error('Failed to get repositories by topic');
        }
    }

    /**
     * Sync repository to database (tags the row with the adapter's forge)
     */
    async syncRepositoryToDb(owner: string, name: string) {
        try {
            const repoData = await this.getRepositoryDetails(owner, name);

            const repository = await prisma.repository.upsert({
                where: { forge_owner_name: { forge: this.adapter.forge, owner, name } },
                create: {
                    owner: repoData.owner,
                    name: repoData.name,
                    fullName: repoData.fullName,
                    forge: this.adapter.forge,
                    forgeRepoId: String(repoData.id),
                    description: repoData.description,
                    stars: repoData.stars,
                    forks: repoData.forks,
                    watchers: repoData.watchers,
                    openIssues: repoData.openIssues,
                    language: repoData.language,
                    topics: repoData.topics,
                    htmlUrl: repoData.htmlUrl,
                    lastFetched: new Date(),
                },
                update: {
                    description: repoData.description,
                    stars: repoData.stars,
                    forks: repoData.forks,
                    watchers: repoData.watchers,
                    openIssues: repoData.openIssues,
                    language: repoData.language,
                    topics: repoData.topics,
                    lastFetched: new Date(),
                },
            });

            return repository;
        } catch (error: any) {
            logger.error(`Failed to sync repository ${owner}/${name}:`, error);
            throw error;
        }
    }

    /**
     * Batch update repositories
     */
    async batchUpdateRepositories(repos: Array<{ owner: string; name: string }>) {
        const results = [];

        for (const repo of repos) {
            try {
                const updated = await this.syncRepositoryToDb(repo.owner, repo.name);
                results.push(updated);
            } catch (error) {
                logger.error(`Failed to update ${repo.owner}/${repo.name}:`, error);
            }
        }

        return results;
    }

    // ============================================
    // TWO-WAY FORGE ACTIONS (write-back via user token)
    //
    // Ported from gh-social (githubApi.ts: starAction, followAction,
    // hasIStarredTheRepo, amIFollowingTheUser). These require a per-user token
    // — construct the service with `new GitHubService(userAccessToken)` (or an
    // adapter built with a token). The shared app token used by the singleton
    // MUST NOT be used here, so each method guards against it.
    // ============================================

    /**
     * Guard: write actions require a per-user token, never the shared
     * app/server token. Throws a clear error when the service was built without
     * an explicit token.
     */
    private assertUserToken(): void {
        if (!this.userAccessToken && !this.adapter.hasUserToken) {
            throw new Error(
                'A GitHub user access token is required for write actions. ' +
                'Construct GitHubService with the user OAuth token.'
            );
        }
    }

    /**
     * Star a repository on behalf of the authenticated user.
     * Idempotent: starring an already-starred repo still resolves to starred.
     * @param fullName - "owner/repo"
     * @returns true when the repo is starred after the call.
     */
    async starRepo(fullName: string): Promise<boolean> {
        this.assertUserToken();
        const { owner, repo } = parseRepoFullName(fullName);
        try {
            return await this.adapter.starRepo(owner, repo);
        } catch (error: unknown) {
            logger.error(`Failed to star repo ${fullName}:`, error);
            throw new Error('Failed to star repository on GitHub');
        }
    }

    /**
     * Remove a star from a repository.
     * Idempotent: unstarring a not-starred repo still resolves to not-starred.
     * @returns true when the repo is no longer starred after the call.
     */
    async unstarRepo(fullName: string): Promise<boolean> {
        this.assertUserToken();
        const { owner, repo } = parseRepoFullName(fullName);
        try {
            return await this.adapter.unstarRepo(owner, repo);
        } catch (error: unknown) {
            logger.error(`Failed to unstar repo ${fullName}:`, error);
            throw new Error('Failed to unstar repository on GitHub');
        }
    }

    /**
     * Live check: has the authenticated user starred this repo?
     * Both forges return 204 when starred and 404 when not.
     */
    async hasStarred(fullName: string): Promise<boolean> {
        this.assertUserToken();
        const { owner, repo } = parseRepoFullName(fullName);
        try {
            return await this.adapter.hasStarred(owner, repo);
        } catch (error: unknown) {
            logger.error(`Failed to check star status for ${fullName}:`, error);
            throw new Error('Failed to check star status on GitHub');
        }
    }

    /**
     * Follow a user on behalf of the authenticated user. Idempotent.
     * @returns true when the user is followed after the call.
     */
    async followUser(username: string): Promise<boolean> {
        this.assertUserToken();
        const normalized = normalizeUsername(username);
        try {
            return await this.adapter.followUser(normalized);
        } catch (error: unknown) {
            logger.error(`Failed to follow user ${normalized}:`, error);
            throw new Error('Failed to follow user on GitHub');
        }
    }

    /**
     * Unfollow a user. Idempotent.
     * @returns true when the user is no longer followed after the call.
     */
    async unfollowUser(username: string): Promise<boolean> {
        this.assertUserToken();
        const normalized = normalizeUsername(username);
        try {
            return await this.adapter.unfollowUser(normalized);
        } catch (error: unknown) {
            logger.error(`Failed to unfollow user ${normalized}:`, error);
            throw new Error('Failed to unfollow user on GitHub');
        }
    }

    /**
     * Live check: is the authenticated user following this user?
     * Both forges return 204 when following and 404 when not.
     */
    async isFollowing(username: string): Promise<boolean> {
        this.assertUserToken();
        const normalized = normalizeUsername(username);
        try {
            return await this.adapter.isFollowing(normalized);
        } catch (error: unknown) {
            logger.error(`Failed to check follow status for ${normalized}:`, error);
            throw new Error('Failed to check follow status on GitHub');
        }
    }

    /**
     * Get rate limit status
     */
    async getRateLimit() {
        try {
            return await this.adapter.getRateLimit();
        } catch (error: any) {
            logger.error('Failed to get rate limit:', error);
            throw new Error('Failed to get rate limit');
        }
    }

    /**
     * Helper: Get date for trending period
     */
    private getTrendingDate(period: 'daily' | 'weekly' | 'monthly'): string {
        const now = new Date();
        const daysAgo = {
            daily: 1,
            weekly: 7,
            monthly: 30,
        }[period];

        const date = new Date(now.getTime() - daysAgo * 24 * 60 * 60 * 1000);
        return date.toISOString().split('T')[0];
    }
}

/** Same service API against any forge. */
export function forgeService(forge: ForgeKind, token?: string, baseUrl?: string): GitHubService {
    return new GitHubService(token, createForgeAdapter({ forge, token, baseUrl }));
}

// Export singleton instance (GitHub, app token)
export const githubService = new GitHubService();
