import { Router } from 'express';
import { authenticate } from '../middleware/auth';
import { githubImportPreviewLimiter, githubImportStartLimiter } from '../middleware/rateLimiter';
import { githubImportController } from '../controllers/githubImportController';

const router = Router();

// Public: a visitor can preview their GitHub repos before signing up. Rate
// limited by IP only (no account exists yet at this point).
router.post('/preview', githubImportPreviewLimiter, githubImportController.preview);

// Requires a Ritgram session + an already-connected Rithub (Gitea) account —
// the migrated repos land under that account's own login.
router.post('/start', authenticate, githubImportStartLimiter, githubImportController.start);

export default router;
