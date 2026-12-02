import { Response } from 'express';
import prisma from '../utils/prisma';
import logger from '../utils/logger';
import { AuthRequest } from '../middleware/auth';
import { asyncHandler, Errors } from '../middleware/errorHandler';
import { FORGE_DEFAULT_BASE_URL, FORGE_KINDS, ForgeKind, RIT_FORGE, RitForgeAdapter, forgeAdapterForUser, isForgeKind } from '../forge';
import {
  listForgeConnections,
  removeForgeConnection,
  upsertForgeConnection,
} from '../services/forgeConnectionService';

function parseForgeParam(value: string): ForgeKind {
  if (!isForgeKind(value)) {
    throw Errors.badRequest(`Unknown forge "${value}". Expected one of: ${FORGE_KINDS.join(', ')}`);
  }
  return value;
}

/** Only allow https (or http on localhost) Rithub instances. */
function parseBaseUrl(raw: unknown): string | undefined {
  if (raw === undefined || raw === null || raw === '') return undefined;
  if (typeof raw !== 'string') throw Errors.badRequest('baseUrl must be a string');
  let url: URL;
  try {
    url = new URL(raw);
  } catch {
    throw Errors.badRequest('baseUrl must be a valid URL');
  }
  const isLocal = url.hostname === 'localhost' || url.hostname === '127.0.0.1';
  if (url.protocol !== 'https:' && !(url.protocol === 'http:' && isLocal)) {
    throw Errors.badRequest('baseUrl must use https');
  }
  return `${url.protocol}//${url.host}`;
}

export const forgeController = {
  /** GET /api/v1/forges — connections for the current user (never returns tokens). */
  list: asyncHandler(async (req: AuthRequest, res: Response) => {
    const connections = await listForgeConnections(req.userId!);
    res.json({
      success: true,
      data: {
        connections,
        available: FORGE_KINDS.map((forge) => ({
          forge,
          baseUrl: FORGE_DEFAULT_BASE_URL[forge],
          connected: connections.some((c) => c.forge === forge),
        })),
      },
    });
  }),

  /**
   * POST /api/v1/forges/rit/connect (alias: /forges/<rit-forge-key>/connect)  { token, baseUrl? }
   * Verifies the token against GET /api/v1/user on the instance before storing it.
   */
  connectRit: asyncHandler(async (req: AuthRequest, res: Response) => {
    const userId = req.userId!;
    const token = typeof req.body?.token === 'string' ? req.body.token.trim() : '';
    if (token.length < 20 || token.length > 256) {
      throw Errors.badRequest('A Rithub access token (20-256 characters) is required', 'token');
    }
    const baseUrl = parseBaseUrl(req.body?.baseUrl);

    const adapter = new RitForgeAdapter(token, baseUrl);
    let me;
    try {
      me = await adapter.getAuthenticatedUser();
    } catch (error: unknown) {
      const status = (error as { status?: number }).status;
      if (status === 401 || status === 403) {
        throw Errors.unauthorized('Rithub rejected this token');
      }
      logger.error('Rithub connect: token verification failed', error);
      throw Errors.badRequest('Could not reach Rithub to verify the token');
    }

    const info = await upsertForgeConnection({
      userId,
      forge: RIT_FORGE,
      accessToken: token,
      forgeUserId: me.id,
      login: me.login,
      tokenType: 'pat',
      baseUrl: baseUrl ?? null,
      avatarUrl: me.avatarUrl,
      profileUrl: me.htmlUrl,
    });

    res.status(201).json({ success: true, data: { connection: info, profile: me } });
  }),

  /** DELETE /api/v1/forges/:forge */
  disconnect: asyncHandler(async (req: AuthRequest, res: Response) => {
    const userId = req.userId!;
    const forge = parseForgeParam(req.params.forge);
    const removed = await removeForgeConnection(userId, forge);
    if (forge === 'github') {
      // Keep the legacy columns consistent, otherwise the fallback would resurrect the token.
      await prisma.user.update({ where: { id: userId }, data: { githubAccessToken: null } });
    }
    res.json({ success: true, data: { forge, removed } });
  }),

  /** GET /api/v1/forges/:forge/me — live profile through the stored credential. */
  me: asyncHandler(async (req: AuthRequest, res: Response) => {
    const forge = parseForgeParam(req.params.forge);
    const adapter = await forgeAdapterForUser(req.userId!, forge);
    if (!adapter) throw Errors.badRequest(`${forge} is not connected for this user`);
    const profile = await adapter.getAuthenticatedUser();
    res.json({ success: true, data: profile });
  }),

  /** GET /api/v1/forges/:forge/repos — the user's own repos on that forge (claim candidates). */
  myRepos: asyncHandler(async (req: AuthRequest, res: Response) => {
    const forge = parseForgeParam(req.params.forge);
    const adapter = await forgeAdapterForUser(req.userId!, forge);
    if (!adapter) throw Errors.badRequest(`${forge} is not connected for this user`);
    const perPage = Math.min(100, Math.max(1, parseInt(String(req.query.perPage ?? '100'), 10) || 100));
    const page = Math.max(1, parseInt(String(req.query.page ?? '1'), 10) || 1);
    const repos = await adapter.listAuthenticatedUserRepos({ page, perPage, sort: 'updated' });
    res.json({ success: true, data: repos, meta: { page, perPage, forge } });
  }),
};
