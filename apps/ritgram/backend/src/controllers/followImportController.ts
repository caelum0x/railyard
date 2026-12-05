import { Response } from 'express';
import { AuthRequest } from '../middleware/auth';
import prisma from '../utils/prisma';
import logger from '../utils/logger';
import {
  importFollowGraph,
  FollowImportHandleInvalidError,
  FollowImportHandleNotFoundError,
  FollowImportPrivateListError,
  FollowImportProviderUnreachableError,
  type FollowImportProvider,
} from '../services/followImportService';

const VALID_PROVIDERS: readonly FollowImportProvider[] = ['bluesky', 'mastodon'];

function isValidProvider(value: unknown): value is FollowImportProvider {
  return typeof value === 'string' && (VALID_PROVIDERS as string[]).includes(value);
}

/** POST /api/v1/follow-import — import follows from Bluesky/Mastodon by matching handles to real Ritgram usernames. */
export async function importFollows(req: AuthRequest, res: Response): Promise<Response> {
  const userId = req.userId;
  if (!userId) {
    return res.status(401).json({ success: false, error: 'Authentication required' });
  }

  const { provider, handle } = (req.body ?? {}) as { provider?: unknown; handle?: unknown };

  if (!isValidProvider(provider)) {
    return res.status(400).json({ success: false, error: 'provider must be "bluesky" or "mastodon"' });
  }
  if (typeof handle !== 'string' || handle.trim().length === 0 || handle.length > 120) {
    return res.status(400).json({ success: false, error: 'handle is required' });
  }

  try {
    const me = await prisma.user.findUnique({ where: { id: userId }, select: { username: true } });
    const result = await importFollowGraph(userId, me?.username ?? null, provider, handle);
    return res.json({ success: true, data: result });
  } catch (error) {
    if (error instanceof FollowImportHandleInvalidError) {
      return res.status(400).json({ success: false, error: error.message });
    }
    if (error instanceof FollowImportHandleNotFoundError) {
      return res.status(404).json({ success: false, error: error.message });
    }
    if (error instanceof FollowImportPrivateListError) {
      return res.status(422).json({ success: false, error: error.message });
    }
    if (error instanceof FollowImportProviderUnreachableError) {
      return res.status(502).json({ success: false, error: error.message });
    }
    logger.error('followImportController: import failed', { error: (error as Error).message });
    return res.status(500).json({ success: false, error: 'Failed to import follows' });
  }
}
