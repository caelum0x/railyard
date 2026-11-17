/**
 * GraphQL Resolvers
 *
 * Implements every Query and Mutation declared in schema.ts.
 * Uses Prisma directly for data access, mirroring the patterns
 * established in the REST controllers.
 */

import { GraphQLScalarType, Kind } from 'graphql';
import type { GraphQLResolveInfo, ValueNode } from 'graphql';
import prisma from '../utils/prisma';
import { FeedService } from '../services/feedService';
import { blockService } from '../services/blockService';
import * as followService from '../services/followService';
import logger from '../utils/logger';
import type { GraphQLContext } from './index';

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/** Convert an opaque base64 cursor to a post creation date for Prisma's skip. */
function decodeCursor(cursor: string): Date {
  return new Date(Buffer.from(cursor, 'base64').toString('utf-8'));
}

/** Encode a post's createdAt timestamp as an opaque cursor. */
function encodeCursor(date: Date): string {
  return Buffer.from(date.toISOString()).toString('base64');
}

function requireAuth(ctx: GraphQLContext): string {
  if (!ctx.userId) {
    throw new Error('Authentication required');
  }
  return ctx.userId;
}

// ---------------------------------------------------------------------------
// Scalar: DateTime
// ---------------------------------------------------------------------------

const DateTimeScalar = new GraphQLScalarType({
  name: 'DateTime',
  description: 'ISO-8601 date-time string',
  serialize(value: unknown): string {
    if (value instanceof Date) return value.toISOString();
    if (typeof value === 'string') return value;
    throw new Error(`DateTime scalar cannot serialize ${typeof value}`);
  },
  parseValue(value: unknown): Date {
    if (typeof value === 'string') return new Date(value);
    throw new Error('DateTime scalar expects a string value');
  },
  parseLiteral(ast: ValueNode): Date {
    if (ast.kind === Kind.STRING) return new Date(ast.value);
    throw new Error('DateTime scalar literal must be a string');
  },
});

// ---------------------------------------------------------------------------
// Shape helpers: map Prisma rows to GraphQL types
// ---------------------------------------------------------------------------

function mapUser(u: {
  id: string;
  username: string | null;
  displayName?: string | null;
  avatar: string | null;
  bio?: string | null;
  verified: boolean;
  _count?: { followers?: number; following?: number };
  subscription?: { tier: string } | null;
}) {
  return {
    id: u.id,
    username: u.username ?? '',
    displayName: u.displayName ?? null,
    avatar: u.avatar,
    bio: u.bio ?? null,
    followersCount: u._count?.followers ?? 0,
    followingCount: u._count?.following ?? 0,
    isVerified: u.verified,
    tier: (u.subscription?.tier ?? 'free') as 'free' | 'pro' | 'enterprise',
  };
}

const USER_OWNER_INCLUDE = {
  _count: { select: { followers: true, following: true } },
  subscription: { select: { tier: true } },
} as const;

/**
 * GitHub avatar URL for a login. GitHub serves a stable, public avatar at this
 * canonical endpoint, so this is a real (resolvable) value, not a placeholder.
 */
function githubAvatarUrl(login: string): string {
  return `https://avatars.githubusercontent.com/${encodeURIComponent(login)}`;
}

/**
 * Resolve the owner of a repository to a real User shape.
 *
 * Resolution order (all real, DB- or GitHub-derived — never fabricated):
 *  1. The Ritgram user who claimed the repo.
 *  2. The Ritgram user whose githubUsername matches the repo's GitHub owner
 *     (they have an account but have not explicitly claimed this repo).
 *  3. A GitHub-derived owner: the real owner login + real GitHub avatar. Counts
 *     are 0 and unverified because the owner has no Ritgram presence — these are
 *     accurate facts about an off-platform owner, not arbitrary stand-ins.
 */
async function resolveRepositoryOwner(repo: {
  id: string;
  owner: string;
  claimedBy: string | null;
  ownerAvatar: string | null;
}) {
  if (repo.claimedBy) {
    const claimer = await prisma.user.findUnique({
      where: { id: repo.claimedBy },
      include: USER_OWNER_INCLUDE,
    });
    if (claimer) return mapUser(claimer);
  }

  const githubUser = await prisma.user.findFirst({
    where: { githubUsername: repo.owner },
    include: USER_OWNER_INCLUDE,
  });
  if (githubUser) return mapUser(githubUser);

  // Off-platform GitHub owner: real login + real avatar, zero on-platform stats.
  return githubDerivedOwner(repo.owner, repo.ownerAvatar);
}

type RepoOwnerInput = {
  id: string;
  owner: string;
  claimedBy: string | null;
  ownerAvatar: string | null;
};

/**
 * Batch-resolve owners for a list of repositories with real data and no N+1
 * queries: one query for claimer users, one for GitHub-username matches.
 */
async function resolveRepositoryOwnersBatch(
  repos: RepoOwnerInput[]
): Promise<Map<string, ReturnType<typeof mapUser> | {
  id: string;
  username: string;
  displayName: string;
  avatar: string;
  bio: null;
  followersCount: number;
  followingCount: number;
  isVerified: boolean;
  tier: 'free';
}>> {
  const claimerIds = Array.from(
    new Set(repos.map((r) => r.claimedBy).filter((id): id is string => Boolean(id)))
  );
  const ownerLogins = Array.from(new Set(repos.map((r) => r.owner)));

  const [claimers, githubUsers] = await Promise.all([
    claimerIds.length
      ? prisma.user.findMany({ where: { id: { in: claimerIds } }, include: USER_OWNER_INCLUDE })
      : Promise.resolve([]),
    ownerLogins.length
      ? prisma.user.findMany({
          where: { githubUsername: { in: ownerLogins } },
          include: USER_OWNER_INCLUDE,
        })
      : Promise.resolve([]),
  ]);

  const claimerById = new Map(claimers.map((u) => [u.id, u]));
  const userByLogin = new Map(
    githubUsers
      .filter((u): u is typeof u & { githubUsername: string } => Boolean(u.githubUsername))
      .map((u) => [u.githubUsername, u])
  );

  const result = new Map<string, ReturnType<typeof mapUser> | ReturnType<typeof githubDerivedOwner>>();
  for (const repo of repos) {
    const claimer = repo.claimedBy ? claimerById.get(repo.claimedBy) : undefined;
    if (claimer) {
      result.set(repo.id, mapUser(claimer));
      continue;
    }
    const ghUser = userByLogin.get(repo.owner);
    if (ghUser) {
      result.set(repo.id, mapUser(ghUser));
      continue;
    }
    result.set(repo.id, githubDerivedOwner(repo.owner, repo.ownerAvatar));
  }
  return result;
}

/** Real GitHub-derived owner shape for an off-platform owner login. */
function githubDerivedOwner(login: string, ownerAvatar: string | null) {
  return {
    id: `gh:${login}`,
    username: login,
    displayName: login,
    avatar: ownerAvatar ?? githubAvatarUrl(login),
    bio: null,
    followersCount: 0,
    followingCount: 0,
    isVerified: false,
    tier: 'free' as const,
  };
}

function mapPost(p: {
  id: string;
  content: string;
  userId: string | null;
  likesCount: number;
  commentsCount: number;
  sharesCount: number;
  createdAt: Date;
  user?: {
    id: string;
    username: string | null;
    displayName?: string | null;
    avatar: string | null;
    bio?: string | null;
    verified: boolean;
    _count?: { followers?: number; following?: number };
    subscription?: { tier: string } | null;
  } | null;
  hashtags?: Array<{ hashtag: { name: string } }>;
}) {
  return {
    id: p.id,
    content: p.content,
    author: p.user ? mapUser(p.user) : { id: p.userId ?? '', username: '' },
    likes: p.likesCount,
    commentsCount: p.commentsCount,
    repostsCount: p.sharesCount,
    hashtags: (p.hashtags ?? []).map((ph) => ph.hashtag.name),
    createdAt: p.createdAt,
  };
}

// ---------------------------------------------------------------------------
// Query resolvers
// ---------------------------------------------------------------------------

const feedServiceInstance = new FeedService();

const Query = {
  async user(
    _parent: unknown,
    args: { username: string },
    _ctx: GraphQLContext,
    _info: GraphQLResolveInfo
  ) {
    const user = await prisma.user.findUnique({
      where: { username: args.username },
      include: {
        _count: { select: { followers: true, following: true } },
        subscription: { select: { tier: true } },
      },
    });
    return user ? mapUser(user) : null;
  },

  async post(
    _parent: unknown,
    args: { id: string },
    _ctx: GraphQLContext,
    _info: GraphQLResolveInfo
  ) {
    const post = await prisma.post.findUnique({
      where: { id: args.id },
      include: {
        user: {
          include: {
            _count: { select: { followers: true, following: true } },
            subscription: { select: { tier: true } },
          },
        },
        hashtags: { include: { hashtag: { select: { name: true } } } },
      },
    });
    return post ? mapPost(post) : null;
  },

  async posts(
    _parent: unknown,
    args: { userId?: string; limit?: number; cursor?: string },
    ctx: GraphQLContext,
    _info: GraphQLResolveInfo
  ) {
    const limit = Math.min(args.limit ?? 20, 100);
    const cursorDate = args.cursor ? decodeCursor(args.cursor) : undefined;

    const where: Record<string, unknown> = {
      type: 'POST',
      isArchived: false,
    };
    if (args.userId) where.userId = args.userId;
    if (cursorDate) where.createdAt = { lt: cursorDate };

    // Exclude blocked users when viewer is authenticated
    if (ctx.userId) {
      const blockedIds = await blockService.getAllBlockedIds(ctx.userId);
      if (blockedIds.length > 0) {
        where.userId = { notIn: blockedIds, ...(args.userId ? { equals: args.userId } : {}) };
      }
    }

    const [posts, totalCount] = await Promise.all([
      prisma.post.findMany({
        where,
        include: {
          user: {
            include: {
              _count: { select: { followers: true, following: true } },
              subscription: { select: { tier: true } },
            },
          },
          hashtags: { include: { hashtag: { select: { name: true } } } },
        },
        orderBy: { createdAt: 'desc' },
        take: limit + 1,
      }),
      prisma.post.count({ where }),
    ]);

    const hasNextPage = posts.length > limit;
    const items = hasNextPage ? posts.slice(0, limit) : posts;

    const edges = items.map((p) => ({
      cursor: encodeCursor(p.createdAt),
      node: mapPost(p),
    }));

    return {
      edges,
      pageInfo: {
        hasNextPage,
        endCursor: edges.length > 0 ? edges[edges.length - 1].cursor : null,
      },
      totalCount,
    };
  },

  async repository(
    _parent: unknown,
    args: { owner: string; name: string },
    _ctx: GraphQLContext,
    _info: GraphQLResolveInfo
  ) {
    const repo = await prisma.repository.findUnique({
      where: { forge_owner_name: { forge: 'github', owner: args.owner, name: args.name } },
    });
    if (!repo) return null;

    const owner = await resolveRepositoryOwner(repo);

    return {
      id: repo.id,
      fullName: repo.fullName,
      description: repo.description,
      stars: repo.stars,
      forks: repo.forks,
      language: repo.language,
      isPrivate: repo.isPrivate, // real GitHub visibility, populated by sync
      owner,
    };
  },

  async feed(
    _parent: unknown,
    args: { limit?: number; cursor?: string },
    ctx: GraphQLContext,
    _info: GraphQLResolveInfo
  ) {
    const userId = requireAuth(ctx);
    const limit = Math.min(args.limit ?? 20, 100);

    // Use cursor → page number mapping (FeedService uses page-based pagination)
    const page = args.cursor ? parseInt(Buffer.from(args.cursor, 'base64').toString('utf-8'), 10) : 1;

    const raw = await feedServiceInstance.getPersonalizedFeed(userId, page, limit);
    const posts: unknown[] = Array.isArray(raw) ? raw : (raw as { posts?: unknown[] }).posts ?? [];

    const mappedPosts = (posts as Array<{
      id: string;
      content: string;
      userId: string | null;
      likesCount: number;
      commentsCount: number;
      sharesCount: number;
      createdAt: Date;
      user?: {
        id: string;
        username: string | null;
        avatar: string | null;
        verified: boolean;
      } | null;
    }>).map((p) => ({
      cursor: encodeCursor(p.createdAt),
      node: mapPost(p),
    }));

    const nextPage = page + 1;
    const hasNextPage = mappedPosts.length >= limit;

    return {
      edges: mappedPosts,
      pageInfo: {
        hasNextPage,
        endCursor: hasNextPage ? Buffer.from(String(nextPage)).toString('base64') : null,
      },
      totalCount: mappedPosts.length,
    };
  },

  async trending(
    _parent: unknown,
    _args: Record<string, never>,
    _ctx: GraphQLContext,
    _info: GraphQLResolveInfo
  ) {
    const [trendingPosts, trendingRepos, trendingUsers] = await Promise.all([
      prisma.post.findMany({
        where: { type: 'POST', isArchived: false },
        include: {
          user: {
            include: {
              _count: { select: { followers: true, following: true } },
              subscription: { select: { tier: true } },
            },
          },
          hashtags: { include: { hashtag: { select: { name: true } } } },
        },
        orderBy: { likesCount: 'desc' },
        take: 10,
      }),
      prisma.repository.findMany({
        where: { trending: true },
        orderBy: { trendingScore: 'desc' },
        take: 10,
      }),
      prisma.user.findMany({
        where: { isBanned: false },
        include: {
          _count: { select: { followers: true, following: true } },
          subscription: { select: { tier: true } },
        },
        orderBy: { createdAt: 'desc' },
        take: 10,
      }),
    ]);

    const ownersByRepoId = await resolveRepositoryOwnersBatch(trendingRepos);

    return {
      posts: trendingPosts.map(mapPost),
      repositories: trendingRepos.map((r) => ({
        id: r.id,
        fullName: r.fullName,
        description: r.description,
        stars: r.stars,
        forks: r.forks,
        language: r.language,
        isPrivate: r.isPrivate, // real GitHub visibility, populated by sync
        owner: ownersByRepoId.get(r.id) ?? githubDerivedOwner(r.owner, r.ownerAvatar),
      })),
      users: trendingUsers.map(mapUser),
    };
  },
};

// ---------------------------------------------------------------------------
// Mutation resolvers
// ---------------------------------------------------------------------------

const Mutation = {
  async createPost(
    _parent: unknown,
    args: { input: { content: string; hashtags?: string[]; repoOwner?: string; repoName?: string; mediaUrls?: string[] } },
    ctx: GraphQLContext,
    _info: GraphQLResolveInfo
  ) {
    const userId = requireAuth(ctx);

    const account = await prisma.account.findFirst({ where: { userId } });
    if (!account) throw new Error('Account not found');

    let repositoryId: string | null = null;
    if (args.input.repoOwner && args.input.repoName) {
      const repo = await prisma.repository.findUnique({
        where: { forge_owner_name: { forge: 'github', owner: args.input.repoOwner, name: args.input.repoName } },
      });
      if (repo) repositoryId = repo.id;
    }

    const post = await prisma.post.create({
      data: {
        accountId: account.id,
        userId,
        content: args.input.content,
        mediaUrls: args.input.mediaUrls ?? [],
        repositoryId,
        type: 'POST',
      },
      include: {
        user: {
          include: {
            _count: { select: { followers: true, following: true } },
            subscription: { select: { tier: true } },
          },
        },
        hashtags: { include: { hashtag: { select: { name: true } } } },
      },
    });

    logger.info(`GraphQL createPost: postId=${post.id} userId=${userId}`);
    return mapPost(post);
  },

  async likePost(
    _parent: unknown,
    args: { postId: string },
    ctx: GraphQLContext,
    _info: GraphQLResolveInfo
  ) {
    const userId = requireAuth(ctx);

    const account = await prisma.account.findFirst({ where: { userId } });
    if (!account) throw new Error('Account not found');

    const existing = await prisma.like.findFirst({
      where: { postId: args.postId, accountId: account.id },
    });

    let updatedPost;
    if (existing) {
      // Unlike: remove the like and decrement counter
      await prisma.$transaction([
        prisma.like.delete({ where: { id: existing.id } }),
        prisma.post.update({
          where: { id: args.postId },
          data: { likesCount: { decrement: 1 } },
        }),
      ]);
    } else {
      // Like: create the like and increment counter
      await prisma.$transaction([
        prisma.like.create({ data: { postId: args.postId, accountId: account.id, userId } }),
        prisma.post.update({
          where: { id: args.postId },
          data: { likesCount: { increment: 1 } },
        }),
      ]);
    }

    updatedPost = await prisma.post.findUniqueOrThrow({
      where: { id: args.postId },
      include: {
        user: {
          include: {
            _count: { select: { followers: true, following: true } },
            subscription: { select: { tier: true } },
          },
        },
        hashtags: { include: { hashtag: { select: { name: true } } } },
      },
    });

    return mapPost(updatedPost);
  },

  async followUser(
    _parent: unknown,
    args: { userId: string },
    ctx: GraphQLContext,
    _info: GraphQLResolveInfo
  ) {
    const currentUserId = requireAuth(ctx);
    if (currentUserId === args.userId) throw new Error('Cannot follow yourself');

    // `followService` is the single shared implementation of the
    // Account-resolution fix (same bug class, same fix, as the
    // already-shipped userController.ts fix, commit `21acdbaa` — this
    // mutation's `followerId`/`followingId` write used raw User ids
    // against an Account FK and would 500 on every real attempt; see
    // followService.ts for the full history).
    try {
      const alreadyFollowing = await followService.isFollowing(currentUserId, args.userId);
      if (alreadyFollowing) {
        await followService.unfollowUser(currentUserId, args.userId);
      } else {
        await followService.followUser(currentUserId, args.userId);
      }
    } catch (err) {
      if (err instanceof followService.FollowAccountMissingError) {
        throw new Error('User not found');
      }
      throw err;
    }

    const target = await prisma.user.findUniqueOrThrow({
      where: { id: args.userId },
      include: {
        _count: { select: { followers: true, following: true } },
        subscription: { select: { tier: true } },
      },
    });

    return mapUser(target);
  },
};

// ---------------------------------------------------------------------------
// Export
// ---------------------------------------------------------------------------

export const resolvers = {
  DateTime: DateTimeScalar,
  Query,
  Mutation,
};
