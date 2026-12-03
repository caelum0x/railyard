import { Octokit } from '@octokit/rest';
import { Prisma } from '@prisma/client';
import prisma from '../utils/prisma';
import { Errors } from '../middleware/errorHandler';
import { publicForgeAdapter, ForgeKind, RIT_FORGE } from '../forge';

const octokit = new Octokit({
  auth: process.env.GITHUB_TOKEN, // Optional: for higher rate limits
});

export const repositoryService = {
  // Fetch and cache repository data from GitHub or the engine
  async fetchRepository(owner: string, name: string, forge: ForgeKind = 'github') {
    try {
      if (forge === RIT_FORGE) {
        const repo = await publicForgeAdapter(RIT_FORGE).getRepo(owner, name);
        return prisma.repository.upsert({
          where: { forge_owner_name: { forge: RIT_FORGE, owner, name } },
          create: {
            owner,
            name,
            forge: RIT_FORGE,
            forgeRepoId: repo.id,
            fullName: repo.fullName,
            description: repo.description,
            stars: repo.stars,
            forks: repo.forks,
            watchers: repo.watchers,
            openIssues: repo.openIssues,
            language: repo.language,
            topics: repo.topics,
            htmlUrl: repo.htmlUrl,
            isPrivate: repo.isPrivate,
            ownerAvatar: repo.avatarUrl || null,
            lastFetched: new Date(),
          },
          update: {
            forgeRepoId: repo.id,
            description: repo.description,
            stars: repo.stars,
            forks: repo.forks,
            watchers: repo.watchers,
            openIssues: repo.openIssues,
            language: repo.language,
            topics: repo.topics,
            htmlUrl: repo.htmlUrl,
            isPrivate: repo.isPrivate,
            ownerAvatar: repo.avatarUrl || null,
            lastFetched: new Date(),
          },
        });
      }

      const { data } = await octokit.repos.get({ owner, repo: name });

      const repository = await prisma.repository.upsert({
        where: { forge_owner_name: { forge: 'github', owner, name } },
        create: {
          owner,
          name,
          forge: 'github',
          fullName: data.full_name,
          description: data.description,
          stars: data.stargazers_count,
          forks: data.forks_count,
          language: data.language,
          topics: data.topics || [],
          htmlUrl: data.html_url,
          isPrivate: data.private ?? false,
          ownerAvatar: data.owner?.avatar_url ?? null,
          lastFetched: new Date(),
        },
        update: {
          description: data.description,
          stars: data.stargazers_count,
          forks: data.forks_count,
          language: data.language,
          topics: data.topics || [],
          isPrivate: data.private ?? false,
          ownerAvatar: data.owner?.avatar_url ?? null,
          lastFetched: new Date(),
        },
      });

      return repository;
    } catch (error: any) {
      if (error.status === 404) {
        throw Errors.notFound('Repository');
      }
      throw error;
    }
  },

  // Get or fetch repository
  async getRepository(owner: string, name: string, forge: ForgeKind = 'github') {
    const existing = await prisma.repository.findUnique({
      where: { forge_owner_name: { forge, owner, name } },
    });

    // Refresh if older than 1 hour
    if (existing && existing.lastFetched && Date.now() - existing.lastFetched.getTime() < 3600000) {
      return existing;
    }

    return this.fetchRepository(owner, name, forge);
  },

  // Search repositories — merges our own DB (any forge, including the engine) with
  // a live GitHub search AND a live Rithub/the engine search, so a Rithub repo
  // that was never cached into our DB (e.g. just imported, never viewed via
  // Ritgram's own repo page) still shows up instead of only GitHub-origin
  // repos being discoverable live (plan §5.4).
  async searchRepositories(query: string, limit = 20) {
    const [dbResult, githubResult, ritResult] = await Promise.allSettled([
      prisma.repository.findMany({
        where: {
          OR: [
            { fullName: { contains: query, mode: 'insensitive' } },
            { description: { contains: query, mode: 'insensitive' } },
          ],
        },
        select: {
          owner: true,
          name: true,
          fullName: true,
          description: true,
          stars: true,
          language: true,
          htmlUrl: true,
          forge: true,
        },
        orderBy: { stars: 'desc' },
        take: limit,
      }),
      octokit.search.repos({ q: query, per_page: limit, sort: 'stars' }),
      publicForgeAdapter(RIT_FORGE).searchRepos(query, { limit }),
    ]);

    const dbRepos =
      dbResult.status === 'fulfilled'
        ? dbResult.value.map((repo) => ({
            owner: repo.owner,
            name: repo.name,
            fullName: repo.fullName,
            description: repo.description,
            stars: repo.stars,
            language: repo.language,
            htmlUrl: repo.htmlUrl,
            forge: repo.forge,
          }))
        : [];

    const seen = new Set(dbRepos.map((r) => `${r.forge}:${r.fullName.toLowerCase()}`));

    const githubRepos =
      githubResult.status === 'fulfilled'
        ? githubResult.value.data.items
            .filter((repo) => !seen.has(`github:${repo.full_name.toLowerCase()}`))
            .map((repo) => ({
              owner: repo.owner?.login || '',
              name: repo.name,
              fullName: repo.full_name,
              description: repo.description,
              stars: repo.stargazers_count,
              language: repo.language,
              htmlUrl: repo.html_url,
              forge: 'github' as const,
            }))
        : [];

    const ritRepos =
      ritResult.status === 'fulfilled'
        ? ritResult.value
            .filter((repo) => !seen.has(`${RIT_FORGE}:${repo.fullName.toLowerCase()}`))
            .map((repo) => ({
              owner: repo.owner,
              name: repo.name,
              fullName: repo.fullName,
              description: repo.description,
              stars: repo.stars,
              language: repo.language,
              htmlUrl: repo.htmlUrl,
              forge: RIT_FORGE,
            }))
        : [];

    return [...dbRepos, ...ritRepos, ...githubRepos]
      .sort((a, b) => b.stars - a.stars)
      .slice(0, limit);
  },

  // Get trending repositories — merges our own DB (any forge: GitHub rows
  // and Rithub/the engine rows) with GitHub's live trending search (plan §5.4:
  // this endpoint was GitHub-only before). Our own repos are listed first —
  // a brand-new Rithub repo legitimately has 0 GitHub-scale stars, so a pure
  // star-count sort would always bury every Rithub row under global GitHub
  // trending noise that has nothing to do with this platform. GitHub's live
  // trending repos fill the remaining slots as supplementary content.
  async getTrending(language?: string, limit = 20) {
    const date = new Date();
    date.setDate(date.getDate() - 7); // Last week

    let query = `created:>${date.toISOString().split('T')[0]}`;
    if (language) query += ` language:${language}`;

    const dbWhere: Prisma.RepositoryWhereInput = language
      ? { language: { equals: language, mode: 'insensitive' } }
      : {};

    const [dbResult, githubResult] = await Promise.allSettled([
      prisma.repository.findMany({
        where: dbWhere,
        select: {
          owner: true,
          name: true,
          fullName: true,
          description: true,
          stars: true,
          language: true,
          htmlUrl: true,
          forge: true,
        },
        orderBy: { stars: 'desc' },
        take: limit,
      }),
      octokit.search.repos({ q: query, per_page: limit, sort: 'stars' }),
    ]);

    const dbRepos =
      dbResult.status === 'fulfilled'
        ? dbResult.value.map((repo) => ({
            owner: repo.owner,
            name: repo.name,
            fullName: repo.fullName,
            description: repo.description,
            stars: repo.stars,
            language: repo.language,
            htmlUrl: repo.htmlUrl,
            forge: repo.forge,
          }))
        : [];

    const seen = new Set(dbRepos.map((r) => `github:${r.fullName.toLowerCase()}`));

    const githubRepos =
      githubResult.status === 'fulfilled'
        ? githubResult.value.data.items
            .filter((repo) => !seen.has(`github:${repo.full_name.toLowerCase()}`))
            .map((repo) => ({
              owner: repo.owner?.login || '',
              name: repo.name,
              fullName: repo.full_name,
              description: repo.description,
              stars: repo.stargazers_count,
              language: repo.language,
              htmlUrl: repo.html_url,
              forge: 'github' as const,
            }))
        : [];

    // Own repos first (each group already sorted by stars internally), then
    // GitHub's live trending fills the rest — see comment above.
    return [...dbRepos, ...githubRepos].slice(0, limit);
  },

  /**
   * Public, DB-only listing for the web app's sitemap — every active,
   * non-private repo row, newest-updated first. Deliberately filters
   * `isPrivate: false` and `status: 'active'` at the query itself (unlike
   * `getTrending` above, which has no such filter at all): a sitemap is
   * public by definition, so a stale `isPrivate: false` row here is the
   * same pre-existing cache-staleness risk `repoVisibilityGuard.ts`
   * documents (RIT-LEG, 2026-12-02) for every other listing surface, not a
   * new one — but it must not regress to *zero* filtering the way the
   * trending query currently does. A full live-forge recheck per row
   * (what the guard does for a single page view) isn't viable for a bulk
   * listing of hundreds of rows on every sitemap fetch; this DB filter
   * plus the existing ~10-minute `syncRitRepos` resync cadence is the same
   * trust model every other public listing page in this app already
   * relies on.
   */
  async listPublicForSitemap(limit = 2000) {
    return prisma.repository.findMany({
      where: { isPrivate: false, status: 'active' },
      select: { owner: true, name: true, forge: true, updatedAt: true },
      orderBy: { updatedAt: 'desc' },
      take: Math.min(limit, 5000),
    });
  },

  // Get repository with post count
  async getRepositoryWithStats(owner: string, name: string, forge: ForgeKind = 'github') {
    const repository = await this.getRepository(owner, name, forge);
    
    const [postCount, followerCount] = await Promise.all([
      prisma.post.count({ where: { repositoryId: repository.id } }),
      prisma.repositoryFollow.count({ where: { repositoryId: repository.id } }),
    ]);

    return {
      ...repository,
      postCount,
      followerCount,
    };
  },

  // Follow repository
  async followRepository(userId: string, repositoryId: string) {
    return prisma.repositoryFollow.create({
      data: { userId, repositoryId },
    });
  },

  // Unfollow repository
  async unfollowRepository(userId: string, repositoryId: string) {
    return prisma.repositoryFollow.delete({
      where: { userId_repositoryId: { userId, repositoryId } },
    });
  },

  // Check if user follows repository
  async isFollowing(userId: string, repositoryId: string) {
    const follow = await prisma.repositoryFollow.findUnique({
      where: { userId_repositoryId: { userId, repositoryId } },
    });
    return !!follow;
  },
};
