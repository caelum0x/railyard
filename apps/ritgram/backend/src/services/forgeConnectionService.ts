import prisma from '../utils/prisma';
import logger from '../utils/logger';
import { ForgeKind, isForgeKind } from '../forge/types';

/**
 * Per-user forge connections.
 *
 * Replaces "read User.githubAccessToken" as the single way to obtain a user's
 * forge credential. Existing GitHub users keep working through the fallback:
 * if no ForgeConnection row exists yet, the legacy column is used (and the
 * migration backfilled one row per user that had a token anyway).
 */

export interface ForgeConnectionInfo {
  forge: ForgeKind;
  login: string | null;
  forgeUserId: string | null;
  baseUrl: string | null;
  avatarUrl: string | null;
  profileUrl: string | null;
  tokenType: string;
  connectedAt: Date;
  updatedAt: Date;
}

export interface ForgeCredential {
  forge: ForgeKind;
  accessToken: string;
  login: string | null;
  baseUrl: string | null;
}

export interface UpsertForgeConnectionInput {
  userId: string;
  forge: ForgeKind;
  accessToken: string;
  forgeUserId?: string | null;
  login?: string | null;
  tokenType?: 'oauth' | 'pat';
  scopes?: string[];
  baseUrl?: string | null;
  avatarUrl?: string | null;
  profileUrl?: string | null;
}

/** Resolve a usable credential for (user, forge), honoring the legacy GitHub column. */
export async function getForgeCredential(userId: string, forge: ForgeKind): Promise<ForgeCredential | null> {
  const row = await prisma.forgeConnection.findUnique({
    where: { userId_forge: { userId, forge } },
    select: { accessToken: true, login: true, baseUrl: true },
  });
  if (row?.accessToken) {
    return { forge, accessToken: row.accessToken, login: row.login, baseUrl: row.baseUrl };
  }
  if (forge === 'github') {
    const user = await prisma.user.findUnique({
      where: { id: userId },
      select: { githubAccessToken: true, githubUsername: true },
    });
    if (user?.githubAccessToken) {
      return { forge, accessToken: user.githubAccessToken, login: user.githubUsername, baseUrl: null };
    }
  }
  return null;
}

/** Convenience used by the many GitHub-only call sites: token or null. */
export async function getGitHubAccessToken(userId: string): Promise<string | null> {
  const cred = await getForgeCredential(userId, 'github');
  return cred?.accessToken ?? null;
}

export async function upsertForgeConnection(input: UpsertForgeConnectionInput): Promise<ForgeConnectionInfo> {
  const data = {
    accessToken: input.accessToken,
    forgeUserId: input.forgeUserId ?? null,
    login: input.login ?? null,
    tokenType: input.tokenType ?? 'oauth',
    scopes: input.scopes ?? [],
    baseUrl: input.baseUrl ?? null,
    avatarUrl: input.avatarUrl ?? null,
    profileUrl: input.profileUrl ?? null,
  };
  const row = await prisma.forgeConnection.upsert({
    where: { userId_forge: { userId: input.userId, forge: input.forge } },
    create: { userId: input.userId, forge: input.forge, ...data },
    update: data,
  });
  logger.info(`Forge connection upserted: user=${input.userId} forge=${input.forge} login=${row.login ?? '-'}`);
  return toInfo(row);
}

export async function removeForgeConnection(userId: string, forge: ForgeKind): Promise<boolean> {
  const result = await prisma.forgeConnection.deleteMany({ where: { userId, forge } });
  return result.count > 0;
}

export async function listForgeConnections(userId: string): Promise<ForgeConnectionInfo[]> {
  const rows = await prisma.forgeConnection.findMany({ where: { userId }, orderBy: { createdAt: 'asc' } });
  const infos = rows.filter((r) => isForgeKind(r.forge)).map(toInfo);

  // Surface a legacy GitHub token as a connection even before any dual-write happened.
  if (!infos.some((i) => i.forge === 'github')) {
    const user = await prisma.user.findUnique({
      where: { id: userId },
      select: { githubAccessToken: true, githubUsername: true, githubId: true, createdAt: true, updatedAt: true },
    });
    if (user?.githubAccessToken) {
      infos.unshift({
        forge: 'github',
        login: user.githubUsername,
        forgeUserId: user.githubId,
        baseUrl: null,
        avatarUrl: null,
        profileUrl: user.githubUsername ? `https://github.com/${user.githubUsername}` : null,
        tokenType: 'oauth',
        connectedAt: user.createdAt,
        updatedAt: user.updatedAt,
      });
    }
  }
  return infos;
}

/** Which forges this user can act on (has a credential for). */
export async function connectedForges(userId: string): Promise<ForgeKind[]> {
  return (await listForgeConnections(userId)).map((c) => c.forge);
}

function toInfo(row: {
  forge: string;
  login: string | null;
  forgeUserId: string | null;
  baseUrl: string | null;
  avatarUrl: string | null;
  profileUrl: string | null;
  tokenType: string;
  createdAt: Date;
  updatedAt: Date;
}): ForgeConnectionInfo {
  return {
    forge: row.forge as ForgeKind,
    login: row.login,
    forgeUserId: row.forgeUserId,
    baseUrl: row.baseUrl,
    avatarUrl: row.avatarUrl,
    profileUrl: row.profileUrl,
    tokenType: row.tokenType,
    connectedAt: row.createdAt,
    updatedAt: row.updatedAt,
  };
}
