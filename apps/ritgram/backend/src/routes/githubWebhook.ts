import { Router } from 'express';
import { authenticate } from '../middleware/auth';
import { verifyForgeWebhook } from '../middleware/forgeWebhookAuth';
import {
  handleWebhook,
  registerWebhookHandler,
  deactivateWebhookHandler,
  getWebhookStatusHandler
} from '../controllers/githubWebhookController';
import { validate } from '../middleware/validation';
import { registerWebhookValidator, ownerRepoParamsValidator } from '../validators/githubWebhookValidator';

const router = Router();

// Incoming webhook from GitHub or the engine (HMAC signature verification, no user auth).
// Mounted at both /api/v1/github/webhooks and /api/v1/forge/webhooks; index.ts keeps
// the body raw on the /incoming paths so the signature covers the exact bytes.
router.post('/incoming', verifyForgeWebhook, handleWebhook);

// Webhook management (requires user authentication)
router.post('/register', authenticate, validate(registerWebhookValidator), registerWebhookHandler);
router.delete('/:owner/:repo', authenticate, validate(ownerRepoParamsValidator), deactivateWebhookHandler);
router.get('/:owner/:repo/status', validate(ownerRepoParamsValidator), getWebhookStatusHandler);

export default router;
