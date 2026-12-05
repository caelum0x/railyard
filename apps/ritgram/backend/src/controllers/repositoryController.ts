import { Response } from 'express';
import { AuthRequest } from '../middleware/auth';
import { repositoryService } from '../services/repositoryService';
import { repoTextExportService } from '../services/repoTextExportService';
import prisma from '../utils/prisma';
import { encryptApiKey, decryptApiKey } from '../services/changeStoryService';
import { asyncHandler, Errors } from '../middleware/errorHandler';
import { ForgeKind, isForgeKind, RIT_FORGE, publicForgeAdapter, repoForge } from '../forge';
import { getForgeLogin } from '../services/forgeConnectionService';
import { sanitizePostLocations } from '../utils/postSerializer';
import { isRepoPubliclyVisible, VisibilityCheckableRepo } from '../services/repoVisibilityGuard';
import logger from '../utils/logger';

/** Resolve the `?forge=` query param to a known ForgeKind, defaulting to 'github'. */
function resolveForge(req: AuthRequest): ForgeKind {
  return req.query.forge === RIT_FORGE ? RIT_FORGE : 'github';
}

/**
 * Look up a repository, trying the resolved forge first and falling back to
 * the other known forge on ANY failure of the first attempt -- not just a
 * clean 404. This app's convention is "missing `?forge=` defaults to
 * github" (matches `Repository.forge`'s own schema default), while in
 * production nearly every cached row is actually on Rithub's own forge (0
 * of 265 are `forge:'github'`, confirmed live). The first version of this
 * helper only retried on a 404, which regressed to a raw 500 in production:
 * this box's GitHub calls are unauthenticated (no `GITHUB_TOKEN` set) and
 * already permanently rate-limited (`API rate limit exceeded`, a 403, not a
 * 404), so the primary 'github' attempt for every Rit-forge repo throws a
 * raw octokit `HttpError` that isn't a 404 and isn't an `ApiError` either --
 * it was rethrown as-is and fell through to the generic 500 handler
 * (RIT-PH follow-up #2, 2026-12-04). Now: any primary failure (404, rate
 * limit, network error, whatever) triggers the fallback; if the fallback
 * also fails, this always normalizes to a clean 404 rather than leaking
 * whatever the underlying error was -- a public repo-lookup client should
 * never see a raw 500 for "couldn't find it on either forge". The real
 * errors are still logged server-side. Returns the repository row; callers
 * should read its *actual* `forge` field (via `repoForge()`) rather than
 * trusting the originally-resolved query value, since the fallback may have
 * found it on the other forge.
 */
async function resolveRepositoryAcrossForges<T extends { forge?: string | null }>(
  req: AuthRequest,
  lookup: (forge: ForgeKind) => Promise<T>
): Promise<T> {
  const primary = resolveForge(req);
  const fallback: ForgeKind = primary === RIT_FORGE ? 'github' : RIT_FORGE;
  try {
    return await lookup(primary);
  } catch (primaryError: unknown) {
    try {
      return await lookup(fallback);
    } catch (fallbackError: unknown) {
      logger.warn('resolveRepositoryAcrossForges: lookup failed on both forges', {
        primary,
        fallback,
        primaryError: primaryError instanceof Error ? primaryError.message : String(primaryError),
        fallbackError: fallbackError instanceof Error ? fallbackError.message : String(fallbackError),
      });
      throw Errors.notFound('Repository');
    }
  }
}

/**
 * Forge-aware "does this user own this repository" check (plan §5.4).
 * Previously every ownership gate here only checked `User.githubUsername`,
 * so a user connected only to Rithub could never own/manage their
 * own Rithub repos through these endpoints. An explicit claim
 * (`Repository.claimedBy`) always wins; otherwise the check compares the
 * repo's `owner` against the user's login on *that repo's own forge* —
 * a GitHub repo checks their GitHub login, a Rithub repo checks their
 * Rithub login, each via `getForgeLogin` (which still falls back to the
 * legacy `githubUsername` column for forge: 'github').
 */
async function isRepositoryOwner(
  userId: string,
  repository: { owner: string; forge: string; claimedBy?: string | null }
): Promise<boolean> {
  if (repository.claimedBy && repository.claimedBy === userId) {
    return true;
  }
  const forge: ForgeKind = isForgeKind(repository.forge) ? repository.forge : 'github';
  const login = await getForgeLogin(userId, forge);
  return !!login && login.toLowerCase() === repository.owner.toLowerCase();
}

/**
 * Fail-closed read gate (RIT-LEG, 2026-12-02 privacy incident): a repo's
 * cached `isPrivate` row can be stale, so every public-facing repo read
 * re-verifies against the live forge before serving it, unless the viewer
 * is the repo's own owner (who legitimately sees their own private repos
 * through Ritgram regardless of what the forge's anonymous view shows).
 * Throws 404 — never leaks "this exists but is private" to a non-owner.
 */
async function assertRepoViewable(
  repository: VisibilityCheckableRepo & { claimedBy?: string | null },
  userId: string | undefined
): Promise<void> {
  if (userId && (await isRepositoryOwner(userId, repository))) {
    return;
  }
  const visible = await isRepoPubliclyVisible(repository);
  if (!visible) {
    throw Errors.notFound('Repository');
  }
}

export const repositoryController = {
  // GET /api/repositories/search?q=vscode
  search: asyncHandler(async (req: AuthRequest, res: Response) => {
    const { q } = req.query;
    if (!q || typeof q !== 'string') {
      throw Errors.badRequest('Query required');
    }

    const results = await repositoryService.searchRepositories(q);
    res.json({ repositories: results });
  }),

  // GET /api/repositories/trending?language=typescript
  trending: asyncHandler(async (req: AuthRequest, res: Response) => {
    const { language } = req.query;
    const results = await repositoryService.getTrending(
      language as string | undefined
    );
    res.json({ repositories: results });
  }),

  // GET /api/repositories/sitemap — public, unauthenticated: every active,
  // non-private repo (owner/name/forge/updatedAt only) for the web app's
  // sitemap.ts. See repositoryService.listPublicForSitemap for the
  // isPrivate/status filtering this relies on.
  sitemapList: asyncHandler(async (_req: AuthRequest, res: Response) => {
    const repositories = await repositoryService.listPublicForSitemap();
    res.json({ repositories });
  }),

  // GET /api/repositories/:owner/:name?forge=<rit-forge-key>
  get: asyncHandler(async (req: AuthRequest, res: Response) => {
    const { owner, name } = req.params;
    const repository = await resolveRepositoryAcrossForges(req, (forge) =>
      repositoryService.getRepositoryWithStats(owner, name, forge)
    );
    await assertRepoViewable(repository, req.userId);

    let isFollowing = false;
    if (req.userId) {
      isFollowing = await repositoryService.isFollowing(req.userId, repository.id);
    }

    res.json({ repository, isFollowing });
  }),

  // GET /api/repositories/:owner/:name/stargazers?forge=<...> — public data,
  // proxied through the repo's own forge adapter (RIT-PH, 2026-12-04 fix;
  // see routes/repositories.ts comment for the root cause this replaces).
  // Falls back across forges when the param is missing/wrong (RIT-PH
  // follow-up, 2026-12-04 -- see resolveRepositoryAcrossForges above).
  getStargazers: asyncHandler(async (req: AuthRequest, res: Response) => {
    const { owner, name } = req.params;
    const repository = await resolveRepositoryAcrossForges(req, (forge) =>
      repositoryService.getRepository(owner, name, forge)
    );
    await assertRepoViewable(repository, req.userId);

    const adapter = publicForgeAdapter(repoForge(repository));
    const stargazers = await adapter.listStargazers(repository.owner, repository.name);
    res.json({ stargazers });
  }),

  // GET /api/repositories/:owner/:name/forks?forge=<...> — same as above, forks.
  getForks: asyncHandler(async (req: AuthRequest, res: Response) => {
    const { owner, name } = req.params;
    const repository = await resolveRepositoryAcrossForges(req, (forge) =>
      repositoryService.getRepository(owner, name, forge)
    );
    await assertRepoViewable(repository, req.userId);

    const adapter = publicForgeAdapter(repoForge(repository));
    const forks = await adapter.listForks(repository.owner, repository.name);
    res.json({ forks });
  }),

  // GET /api/repositories/:owner/:name/export/text
  exportText: asyncHandler(async (req: AuthRequest, res: Response) => {
    const { owner, name } = req.params;
    const maxFiles =
      typeof req.query.maxFiles === 'string' ? parseInt(req.query.maxFiles, 10) : undefined;
    const maxFileBytes =
      typeof req.query.maxFileBytes === 'string'
        ? parseInt(req.query.maxFileBytes, 10)
        : undefined;

    const result = await repoTextExportService.exportRepositoryToText(owner, name, {
      maxFiles,
      maxFileBytes,
    });

    res.setHeader('Content-Type', 'text/plain; charset=utf-8');
    res.setHeader('Content-Disposition', `inline; filename="${result.filename}"`);
    res.send(result.content);
  }),

  // GET /api/repositories/:owner/:name/posts?page=1&limit=10
  //
  // Found live, 2026-12-05 (while building the per-repo RSS/Atom feed,
  // RIT idea #2): this used `resolveForge(req)` directly, which defaults
  // to 'github' and never falls back -- unlike `get`/`getStargazers`/
  // `getForks` above, which all use `resolveRepositoryAcrossForges`. Since
  // 0 of 265 production repo rows are `forge:'github'` (confirmed live,
  // same count the RIT-PH fix above already found), every real repo's
  // canonical `/<owner>/<name>` URL -- which carries no `?forge=` hint --
  // 404'd here with "Repository not found" even though the repo page
  // itself resolves fine via the fallback-aware `get` endpoint. This is
  // the same systemic gap on ~12 other sibling endpoints in this file
  // (getSnippets, getMedia, follow, bookmark, change-story, etc.) that
  // still call `resolveForge(req)` directly -- not fixed in this pass,
  // scoped here to the one endpoint the new feed route depends on.
  getPosts: asyncHandler(async (req: AuthRequest, res: Response) => {
    const { owner, name } = req.params;
    const { page = '1', limit = '10' } = req.query;

    const pageNum = Math.max(1, parseInt(page as string) || 1);
    const limitNum = Math.min(50, Math.max(1, parseInt(limit as string) || 10));

    const repository = await resolveRepositoryAcrossForges(req, (forge) =>
      repositoryService.getRepository(owner, name, forge)
    );
    await assertRepoViewable(repository, req.userId);

    const [posts, total] = await Promise.all([
      prisma.post.findMany({
        where: { repositoryId: repository.id },
        include: {
          user: {
            select: { id: true, username: true, avatar: true, verified: true },
          },
          _count: { select: { likes: true, comments: true } },
        },
        orderBy: { createdAt: 'desc' },
        take: limitNum,
        skip: (pageNum - 1) * limitNum,
      }),
      prisma.post.count({ where: { repositoryId: repository.id } }),
    ]);

    res.json({
      posts: sanitizePostLocations(posts, req.userId),
      total,
      pagination: {
        page: pageNum,
        limit: limitNum,
        totalPages: Math.ceil(total / limitNum),
        hasMore: pageNum * limitNum < total,
      },
    });
  }),

  // GET /api/repositories/:owner/:name/snippets?page=1&limit=20
  getSnippets: asyncHandler(async (req: AuthRequest, res: Response) => {
    const { owner, name } = req.params;
    const { page = '1', limit = '20' } = req.query;

    const pageNum = Math.max(1, parseInt(page as string) || 1);
    const limitNum = Math.min(50, Math.max(1, parseInt(limit as string) || 20));

    const repository = await repositoryService.getRepository(owner, name, resolveForge(req));
    await assertRepoViewable(repository, req.userId);

    const [snippets, total] = await Promise.all([
      prisma.codeSnippet.findMany({
        where: { repositoryId: repository.id },
        include: {
          user: {
            select: { id: true, username: true, avatar: true },
          },
        },
        orderBy: { createdAt: 'desc' },
        take: limitNum,
        skip: (pageNum - 1) * limitNum,
      }),
      prisma.codeSnippet.count({ where: { repositoryId: repository.id } }),
    ]);

    res.json({
      snippets,
      total,
      pagination: {
        page: pageNum,
        limit: limitNum,
        totalPages: Math.ceil(total / limitNum),
        hasMore: pageNum * limitNum < total,
      },
    });
  }),

  // GET /api/repositories/:owner/:name/media?page=1&limit=20
  getMedia: asyncHandler(async (req: AuthRequest, res: Response) => {
    const { owner, name } = req.params;
    const { page = '1', limit = '20' } = req.query;

    const pageNum = Math.max(1, parseInt(page as string) || 1);
    const limitNum = Math.min(50, Math.max(1, parseInt(limit as string) || 20));

    const repository = await repositoryService.getRepository(owner, name, resolveForge(req));
    await assertRepoViewable(repository, req.userId);

    // Posts that contain media
    const where = {
      repositoryId: repository.id,
      OR: [
        { mediaUrls: { isEmpty: false } },
        { type: 'IMAGE' as const },
        { type: 'VIDEO' as const },
      ],
    };

    const [posts, total] = await Promise.all([
      prisma.post.findMany({
        where,
        include: {
          user: {
            select: { id: true, username: true, avatar: true, verified: true },
          },
          _count: { select: { likes: true, comments: true } },
        },
        orderBy: { createdAt: 'desc' },
        take: limitNum,
        skip: (pageNum - 1) * limitNum,
      }),
      prisma.post.count({ where }),
    ]);

    res.json({
      posts: sanitizePostLocations(posts, req.userId),
      total,
      pagination: {
        page: pageNum,
        limit: limitNum,
        totalPages: Math.ceil(total / limitNum),
        hasMore: pageNum * limitNum < total,
      },
    });
  }),

  // POST /api/repositories/:owner/:name/follow
  follow: asyncHandler(async (req: AuthRequest, res: Response) => {
    const { owner, name } = req.params;
    const userId = req.userId!;

    const repository = await repositoryService.getRepository(owner, name, resolveForge(req));

    const existingFollow = await prisma.repositoryFollow.findUnique({
      where: { userId_repositoryId: { userId, repositoryId: repository.id } },
    });
    if (existingFollow) {
      throw Errors.badRequest('Repository already followed');
    }

    await repositoryService.followRepository(userId, repository.id);

    res.json({ message: 'Repository followed', following: true });
  }),

  // DELETE /api/repositories/:owner/:name/follow
  unfollow: asyncHandler(async (req: AuthRequest, res: Response) => {
    const { owner, name } = req.params;
    const userId = req.userId!;

    const repository = await repositoryService.getRepository(owner, name, resolveForge(req));
    await repositoryService.unfollowRepository(userId, repository.id);

    res.json({ message: 'Repository unfollowed' });
  }),

  // GET /api/repositories/following
  getFollowing: asyncHandler(async (req: AuthRequest, res: Response) => {
    const userId = req.userId!;

    const follows = await prisma.repositoryFollow.findMany({
      where: { userId },
      include: { repository: true },
      orderBy: { createdAt: 'desc' },
    });

    res.json({ repositories: follows.map(f => f.repository) });
  }),

  // PUT /api/repositories/:owner/:name
  // Update repository profile (customize for Ritgram)
  update: asyncHandler(async (req: AuthRequest, res: Response) => {
    const { owner, name } = req.params;
    const userId = req.userId!;
    const { bio, customName, tags } = req.body;

    const repository = await repositoryService.getRepository(owner, name, resolveForge(req));

    // Verify user owns this repository (forge-aware — their login on the
    // repo's own forge, or an explicit claim).
    if (!(await isRepositoryOwner(userId, repository))) {
      throw Errors.forbidden('Not authorized to update this repository');
    }

    const updatedRepo = await prisma.repository.update({
      where: { id: repository.id },
      data: {
        ...(bio !== undefined && { description: bio }),
        ...(customName !== undefined && { displayName: customName }),
        ...(tags !== undefined && { topics: tags }),
      },
    });

    res.json({ repository: updatedRepo });
  }),

  // DELETE /api/repositories/:owner/:name
  // Remove repository from Ritgram (doesn't delete from GitHub)
  remove: asyncHandler(async (req: AuthRequest, res: Response) => {
    const { owner, name } = req.params;
    const userId = req.userId!;

    const repository = await repositoryService.getRepository(owner, name, resolveForge(req));

    // Verify user owns this repository (forge-aware).
    if (!(await isRepositoryOwner(userId, repository))) {
      throw Errors.forbidden('Not authorized to remove this repository');
    }

    // Soft delete - mark as inactive rather than actual delete
    await prisma.repository.update({
      where: { id: repository.id },
      data: { status: 'inactive' },
    });

    res.json({ message: 'Repository removed from Ritgram' });
  }),

  // GET /api/repositories/:owner/:name/followers
  // Get users who follow this repository
  getFollowers: asyncHandler(async (req: AuthRequest, res: Response) => {
    const { owner, name } = req.params;
    const { page = '1', limit = '20' } = req.query;

    const repository = await repositoryService.getRepository(owner, name, resolveForge(req));
    await assertRepoViewable(repository, req.userId);

    const [followRecords, total] = await Promise.all([
      prisma.repositoryFollow.findMany({
        where: { repositoryId: repository.id },
        orderBy: { createdAt: 'desc' },
        take: parseInt(limit as string),
        skip: (parseInt(page as string) - 1) * parseInt(limit as string),
      }),
      prisma.repositoryFollow.count({ where: { repositoryId: repository.id } }),
    ]);

    // Get user details separately
    const userIds = followRecords.filter(f => f.userId).map(f => f.userId as string);
    const users = await prisma.user.findMany({
      where: { id: { in: userIds } },
      select: { id: true, username: true, avatar: true, verified: true },
    });

    res.json({
      followers: users,
      total,
      pagination: {
        page: parseInt(page as string),
        limit: parseInt(limit as string),
        hasMore: followRecords.length === parseInt(limit as string),
      },
    });
  }),

  // POST /api/repositories/:owner/:name/bookmark
  // Bookmark a repository
  bookmark: asyncHandler(async (req: AuthRequest, res: Response) => {
    const { owner, name } = req.params;
    const userId = req.userId!;

    const repository = await repositoryService.getRepository(owner, name, resolveForge(req));

    // Check if already bookmarked
    const existing = await prisma.repositoryBookmark.findUnique({
      where: {
        userId_repositoryId: {
          userId,
          repositoryId: repository.id,
        },
      },
    });

    if (existing) {
      throw Errors.badRequest('Repository already bookmarked');
    }

    await prisma.repositoryBookmark.create({
      data: {
        userId,
        repositoryId: repository.id,
      },
    });

    res.json({ message: 'Repository bookmarked' });
  }),

  // DELETE /api/repositories/:owner/:name/bookmark
  // Remove bookmark
  removeBookmark: asyncHandler(async (req: AuthRequest, res: Response) => {
    const { owner, name } = req.params;
    const userId = req.userId!;

    const repository = await repositoryService.getRepository(owner, name, resolveForge(req));

    await prisma.repositoryBookmark.delete({
      where: {
        userId_repositoryId: {
          userId,
          repositoryId: repository.id,
        },
      },
    });

    res.json({ message: 'Bookmark removed' });
  }),

  // POST /api/repositories/:owner/:name/change-story
  // Create a repository-scoped "change story" post linked to AITM checkpoint metadata
  createChangeStory: asyncHandler(async (req: AuthRequest, res: Response) => {
    const { owner, name } = req.params;
    const userId = req.userId!;
    const {
      title,
      summary,
      checkpointId,
      fromCheckpointId,
      aitmProjectId,
      diffSummary,
      changedFiles,
    } = req.body || {};

    if (!checkpointId || typeof checkpointId !== 'string') {
      throw Errors.badRequest('checkpointId is required');
    }

    const repository = await repositoryService.getRepository(owner, name, resolveForge(req));
    const isOwner = await isRepositoryOwner(userId, repository);
    if (!isOwner) {
      throw Errors.forbidden('Only repository owners/managers can publish change story posts');
    }

    const account = await prisma.account.findFirst({ where: { userId } });
    if (!account) {
      throw Errors.notFound('Account');
    }

    const parsedFiles = Array.isArray(changedFiles)
      ? changedFiles
      : typeof changedFiles === 'string'
        ? changedFiles.split('\n').map((line: string) => line.trim()).filter(Boolean)
        : [];
    const ds = typeof diffSummary === 'object' && diffSummary
      ? diffSummary
      : { added: 0, removed: 0, modified: 0 };

    const content = [
      `${title || `Change Story for ${owner}/${name}`}`,
      summary || 'Checkpoint-linked repository change story.',
      '',
      '[AITM_CHANGE_STORY]',
      `checkpointId=${checkpointId}`,
      `fromCheckpointId=${fromCheckpointId || ''}`,
      `aitmProjectId=${aitmProjectId || ''}`,
      `diffAdded=${Number((ds as any).added || 0)}`,
      `diffRemoved=${Number((ds as any).removed || 0)}`,
      `diffModified=${Number((ds as any).modified || 0)}`,
      `changedFiles=${JSON.stringify(parsedFiles)}`,
      '[/AITM_CHANGE_STORY]',
    ].join('\n');

    const post = await prisma.post.create({
      data: {
        accountId: account.id,
        userId,
        repositoryId: repository.id,
        repoUrl: `aitm://checkpoint/${checkpointId}`,
        type: 'REPOSITORY',
        content,
        mediaUrls: [],
      },
      include: {
        user: { select: { id: true, username: true, avatar: true, verified: true } },
        repository: true,
      },
    });

    res.status(201).json({ post });
  }),

  // GET /api/repositories/bookmarks
  // Get user's bookmarked repositories
  getBookmarks: asyncHandler(async (req: AuthRequest, res: Response) => {
    const userId = req.userId!;
    const { page = '1', limit = '20' } = req.query;

    const [bookmarkRecords, total] = await Promise.all([
      prisma.repositoryBookmark.findMany({
        where: { userId },
        orderBy: { createdAt: 'desc' },
        take: parseInt(limit as string),
        skip: (parseInt(page as string) - 1) * parseInt(limit as string),
      }),
      prisma.repositoryBookmark.count({ where: { userId } }),
    ]);

    // Get repository details separately
    const repoIds = bookmarkRecords.map(b => b.repositoryId);
    const repositories = await prisma.repository.findMany({
      where: { id: { in: repoIds } },
      include: {
        _count: {
          select: { followers: true, posts: true },
        },
      },
    });

    res.json({
      repositories,
      total,
      pagination: {
        page: parseInt(page as string),
        limit: parseInt(limit as string),
        hasMore: bookmarkRecords.length === parseInt(limit as string),
      },
    });
  }),

  // GET /api/repositories/:owner/:name/aitm-settings
  // Get AITM change story settings for a repository
  getAitmSettings: asyncHandler(async (req: AuthRequest, res: Response) => {
    const { owner, name } = req.params;
    const userId = req.userId!;

    const repository = await repositoryService.getRepository(owner, name, resolveForge(req));

    // Verify ownership
    const isOwner = await isRepositoryOwner(userId, repository);
    if (!isOwner) {
      throw Errors.forbidden('Only repository owners can view AITM settings');
    }

    const settings = await prisma.repositoryAitmSettings.findUnique({
      where: { repositoryId: repository.id },
    });

    if (!settings) {
      return res.json({
        settings: {
          aitmProjectId: null,
          autoGenerateStories: false,
          hasApiKey: false,
        },
      });
    }

    return res.json({
      settings: {
        aitmProjectId: settings.aitmProjectId,
        autoGenerateStories: settings.autoGenerateStories,
        hasApiKey: !!settings.encryptedApiKey,
      },
    });
  }),

  // PUT /api/repositories/:owner/:name/aitm-settings
  // Update AITM change story settings for a repository
  updateAitmSettings: asyncHandler(async (req: AuthRequest, res: Response) => {
    const { owner, name } = req.params;
    const userId = req.userId!;
    const { aitmProjectId, aitmApiKey, autoGenerateStories } = req.body;

    const repository = await repositoryService.getRepository(owner, name, resolveForge(req));

    // Verify ownership
    const isOwner = await isRepositoryOwner(userId, repository);
    if (!isOwner) {
      throw Errors.forbidden('Only repository owners can update AITM settings');
    }

    if (!aitmProjectId || typeof aitmProjectId !== 'string') {
      throw Errors.badRequest('aitmProjectId is required');
    }

    // Build update data
    const updateData: any = {
      aitmProjectId,
      autoGenerateStories: autoGenerateStories === true,
    };

    // Only update API key if a new one is provided
    if (aitmApiKey && typeof aitmApiKey === 'string' && aitmApiKey.trim()) {
      updateData.encryptedApiKey = encryptApiKey(aitmApiKey.trim());
    }

    const settings = await prisma.repositoryAitmSettings.upsert({
      where: { repositoryId: repository.id },
      create: {
        repositoryId: repository.id,
        aitmProjectId,
        encryptedApiKey: aitmApiKey ? encryptApiKey(aitmApiKey.trim()) : '',
        autoGenerateStories: autoGenerateStories === true,
      },
      update: updateData,
    });

    return res.json({
      settings: {
        aitmProjectId: settings.aitmProjectId,
        autoGenerateStories: settings.autoGenerateStories,
        hasApiKey: !!settings.encryptedApiKey,
      },
    });
  }),

  // DELETE /api/repositories/:owner/:name/aitm-settings
  // Remove AITM integration from a repository
  removeAitmSettings: asyncHandler(async (req: AuthRequest, res: Response) => {
    const { owner, name } = req.params;
    const userId = req.userId!;

    const repository = await repositoryService.getRepository(owner, name, resolveForge(req));

    // Verify ownership
    const isOwner = await isRepositoryOwner(userId, repository);
    if (!isOwner) {
      throw Errors.forbidden('Only repository owners can remove AITM settings');
    }

    await prisma.repositoryAitmSettings.deleteMany({
      where: { repositoryId: repository.id },
    });

    return res.json({ message: 'AITM settings removed' });
  }),
};
