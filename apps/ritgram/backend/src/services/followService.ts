import prisma from '../utils/prisma';

/**
 * Canonical Follow read/write path.
 *
 * `Follow.followerId`/`followingId` are required FKs into `Account.id`, but
 * every *other* consumer of this table (feed ranking, recommendations,
 * trending, activity feed, analytics, blocking, data export, muted words,
 * GitHub activity sync) reads the parallel, nullable, User-keyed
 * `followerUserId`/`followingUserId` columns instead. Writing only the
 * Account-keyed columns with raw User ids throws a FK violation on every
 * attempt (confirmed live, 2026-11-17 -- `select count(*) from "Follow"`
 * was 0 in production); writing/reading only the User ids against the
 * Account-keyed columns either 500s the same way or silently matches
 * nothing. The fix (originally shipped in userController.ts, commit
 * `21acdbaa`) is to resolve both sides' real `Account` rows to satisfy the
 * FK *and* write the User-keyed columns so the row is visible everywhere
 * else.
 *
 * This module is the single place that fix now lives. `userController.ts`,
 * `socialController.ts`, the tRPC `social.follow` router, and the GraphQL
 * `followUser` mutation are all parallel surfaces for the same feature and
 * must all call through here rather than re-implementing the Account
 * resolution independently (see `plans/railyard.md`, 2026-11-18 entry, for
 * the rest of this story).
 */

export class FollowSelfError extends Error {
  constructor() {
    super('Cannot follow/unfollow yourself');
    this.name = 'FollowSelfError';
  }
}

export class FollowAccountMissingError extends Error {
  constructor() {
    super('Account record missing for one or both users');
    this.name = 'FollowAccountMissingError';
  }
}

export interface FollowWriteResult {
  following: boolean;
  /** True only when this call actually created a new row (not already following). */
  created: boolean;
}

export interface FollowListItem {
  id: string;
  username: string;
  avatar: string | null;
  bio: string | null;
  verified: boolean;
}

export interface FollowListPage {
  items: FollowListItem[];
  nextCursor?: string;
  hasMore: boolean;
}

const followListUserSelect = {
  id: true,
  username: true,
  avatar: true,
  bio: true,
  verified: true,
} as const;

export async function isFollowing(followerUserId: string, followingUserId: string): Promise<boolean> {
  if (!followerUserId || !followingUserId || followerUserId === followingUserId) {
    return false;
  }
  const existing = await prisma.follow.findUnique({
    where: {
      followerUserId_followingUserId: { followerUserId, followingUserId },
    },
  });
  return !!existing;
}

export async function followUser(followerUserId: string, followingUserId: string): Promise<FollowWriteResult> {
  if (followerUserId === followingUserId) {
    throw new FollowSelfError();
  }

  const existing = await prisma.follow.findUnique({
    where: { followerUserId_followingUserId: { followerUserId, followingUserId } },
  });
  if (existing) {
    return { following: true, created: false };
  }

  const [followerAccount, followingAccount] = await Promise.all([
    prisma.account.findFirst({ where: { userId: followerUserId } }),
    prisma.account.findFirst({ where: { userId: followingUserId } }),
  ]);
  if (!followerAccount || !followingAccount) {
    throw new FollowAccountMissingError();
  }

  await prisma.follow.create({
    data: {
      followerId: followerAccount.id,
      followingId: followingAccount.id,
      followerUserId,
      followingUserId,
    },
  });

  return { following: true, created: true };
}

/** Idempotent: unfollowing a user you don't follow still returns `{ following: false, created: false }`. */
export async function unfollowUser(followerUserId: string, followingUserId: string): Promise<FollowWriteResult> {
  const existing = await prisma.follow.findUnique({
    where: { followerUserId_followingUserId: { followerUserId, followingUserId } },
  });
  if (existing) {
    await prisma.follow.delete({ where: { id: existing.id } });
  }
  return { following: false, created: false };
}

export async function listFollowers(
  targetUserId: string,
  opts: { cursorDate?: Date; limit: number },
): Promise<FollowListPage> {
  const follows = await prisma.follow.findMany({
    where: {
      followingUserId: targetUserId,
      ...(opts.cursorDate ? { createdAt: { lt: opts.cursorDate } } : {}),
    },
    orderBy: { createdAt: 'desc' },
    take: opts.limit + 1,
    include: { followerUser: { select: followListUserSelect } },
  });

  const hasMore = follows.length > opts.limit;
  const page = follows.slice(0, opts.limit);
  const nextCursor = hasMore ? page[page.length - 1].createdAt.toISOString() : undefined;

  return {
    items: page.map((f) => f.followerUser).filter((u): u is FollowListItem => !!u),
    nextCursor,
    hasMore,
  };
}

export async function listFollowing(
  targetUserId: string,
  opts: { cursorDate?: Date; limit: number },
): Promise<FollowListPage> {
  const follows = await prisma.follow.findMany({
    where: {
      followerUserId: targetUserId,
      ...(opts.cursorDate ? { createdAt: { lt: opts.cursorDate } } : {}),
    },
    orderBy: { createdAt: 'desc' },
    take: opts.limit + 1,
    include: { followingUser: { select: followListUserSelect } },
  });

  const hasMore = follows.length > opts.limit;
  const page = follows.slice(0, opts.limit);
  const nextCursor = hasMore ? page[page.length - 1].createdAt.toISOString() : undefined;

  return {
    items: page.map((f) => f.followingUser).filter((u): u is FollowListItem => !!u),
    nextCursor,
    hasMore,
  };
}
