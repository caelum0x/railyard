import { Router } from 'express';
import { authenticate } from '../middleware/auth';
import { followImportLimiter } from '../middleware/rateLimiter';
import { importFollows } from '../controllers/followImportController';

const router = Router();

/**
 * POST /api/v1/follow-import
 * RIT idea #3 ("IDEAS 2026-12-04 (Jev-ranked) — Ritgram", plans/railyard.md):
 * import a new or existing user's Bluesky/Mastodon follow graph, matched
 * by exact username against real Ritgram accounts.
 */
router.post('/', authenticate, followImportLimiter, importFollows);

export default router;
