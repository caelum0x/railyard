import { Router, Request, Response } from 'express';
import { authenticate, AuthRequest } from '../middleware/auth';
import { FORGE_KINDS, ForgeKind, isForgeKind } from '../forge';
import {
  getMergedForgeFeed,
  getPublicSiteActivity,
  getRepoForgeActivity,
  getUserForgeActivity,
} from '../services/forgeActivityService';

const router = Router();

function intParam(value: unknown, fallback: number): number {
  const n = parseInt(String(value ?? ''), 10);
  return Number.isNaN(n) ? fallback : n;
}

function forgeFilter(value: unknown): ForgeKind[] | undefined {
  if (typeof value !== 'string' || !value) return undefined;
  const picked = value.split(',').map((v) => v.trim()).filter(isForgeKind);
  return picked.length > 0 ? picked : undefined;
}

function errorMessage(error: unknown, fallback: string): string {
  return error instanceof Error ? error.message : fallback;
}

/**
 * GET /api/v1/forge-activity/public-site-feed?limit=
 * Real, sitewide, no-auth activity: recently updated/created public Rithub
 * repos + real events polled from them (push/release/star/fork/...). No
 * viewer, no follow graph — meant for the main feed's empty state so a
 * brand-new signup with 0 follows still sees real activity, never a blank
 * page or fake posts. Must stay mounted before any authenticated route below
 * that could otherwise shadow it (it can't here — distinct literal path —
 * but keep it above `/feed` for readability).
 */
router.get('/public-site-feed', async (req: Request, res: Response) => {
  try {
    const feed = await getPublicSiteActivity(intParam(req.query.limit, 20));
    res.json({ success: true, data: feed.items, meta: { generatedAt: feed.generatedAt } });
  } catch (error: unknown) {
    res.status(500).json({ success: false, error: errorMessage(error, 'Failed to load public site activity') });
  }
});

/**
 * GET /api/v1/forge-activity/feed?page=&perPage=&forges=github,<rit-forge-key>
 * Merged feed: GitHub polled + the engine webhook-pushed (+ the engine polled when connected).
 */
router.get('/feed', authenticate, async (req: AuthRequest, res: Response) => {
  try {
    const feed = await getMergedForgeFeed(req.userId!, {
      page: intParam(req.query.page, 1),
      perPage: intParam(req.query.perPage, 20),
      forges: forgeFilter(req.query.forges),
    });
    res.json({
      success: true,
      data: feed.items,
      meta: { page: feed.page, perPage: feed.perPage, hasMore: feed.hasMore, sources: feed.sources },
    });
  } catch (error: unknown) {
    res.status(500).json({ success: false, error: errorMessage(error, 'Failed to load forge activity feed') });
  }
});

/**
 * GET /api/v1/forge-activity/repo/:forge/:owner/:name
 * Public activity for one repository (polled + stored webhook rows).
 */
router.get('/repo/:forge/:owner/:name', async (req: Request, res: Response) => {
  const { forge, owner, name } = req.params;
  if (!isForgeKind(forge)) {
    return res.status(400).json({ success: false, error: `forge must be one of ${FORGE_KINDS.join(', ')}` });
  }
  try {
    const feed = await getRepoForgeActivity(forge, owner, name, {
      page: intParam(req.query.page, 1),
      perPage: intParam(req.query.perPage, 20),
    });
    return res.json({
      success: true,
      data: feed.items,
      meta: { page: feed.page, perPage: feed.perPage, hasMore: feed.hasMore, sources: feed.sources },
    });
  } catch (error: unknown) {
    return res.status(500).json({ success: false, error: errorMessage(error, 'Failed to load repository activity') });
  }
});

/**
 * GET /api/v1/forge-activity/user/:forge/:login
 * Public activity performed by a user on a forge.
 */
router.get('/user/:forge/:login', async (req: Request, res: Response) => {
  const { forge, login } = req.params;
  if (!isForgeKind(forge)) {
    return res.status(400).json({ success: false, error: `forge must be one of ${FORGE_KINDS.join(', ')}` });
  }
  try {
    const page = intParam(req.query.page, 1);
    const perPage = intParam(req.query.perPage, 30);
    const items = await getUserForgeActivity(forge, login, { page, perPage });
    return res.json({ success: true, data: items, meta: { page, perPage, forge } });
  } catch (error: unknown) {
    return res.status(500).json({ success: false, error: errorMessage(error, 'Failed to load user activity') });
  }
});

export default router;
