import { Response } from 'express';
import { AuthRequest } from '../middleware/auth';
import { WebhookRequest } from '../middleware/forgeWebhookAuth';
import {
  processGitHubEvent,
  processForgeEvent,
  registerWebhook,
  deactivateWebhook,
  getRepositoryActivity,
  getWebhookStatus
} from '../services/githubActivityService';
import {
  processGitHubPush,
  processGitHubPullRequest,
  processGitHubRelease,
  processGitHubStar,
  GitHubPushPayload,
  GitHubPRPayload,
  GitHubReleasePayload,
  GitHubStarPayload,
} from '../services/webhookProcessor';
import { toGitHubCompatPayload } from '../forge/webhook/normalize';
import { isForgeKind, RIT_FORGE } from '../forge/types';
import logger from '../utils/logger';
import { asyncHandler, Errors } from '../middleware/errorHandler';
import { isRepoPubliclyVisible } from '../services/repoVisibilityGuard';

/**
 * Route a verified webhook event to the appropriate webhookProcessor handler.
 * Unknown event types are silently skipped.
 */
async function dispatchWebhookProcessor(
  event: string,
  // Payload shapes differ per event; we cast after the switch guard.
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  payload: Record<string, any>
): Promise<void> {
  switch (event) {
    case 'push':
      await processGitHubPush(payload as unknown as GitHubPushPayload);
      break;
    case 'pull_request':
      await processGitHubPullRequest(payload as unknown as GitHubPRPayload);
      break;
    case 'release':
      await processGitHubRelease(payload as unknown as GitHubReleasePayload);
      break;
    case 'star':
      await processGitHubStar(payload as unknown as GitHubStarPayload);
      break;
    default:
      // No post-processing defined for this event type
      break;
  }
}

/**
 * Handle incoming webhook from GitHub or the engine
 * POST /api/v1/github/webhooks/incoming
 * POST /api/v1/forge/webhooks/incoming
 */
export const handleWebhook = asyncHandler(async (req: WebhookRequest, res: Response) => {
  const { event, deliveryId, repositoryId, payload, forge, normalized } = req.webhookData!;

  // Respond immediately (GitHub expects < 10s; the engine records the status too)
  res.status(200).json({ received: true, forge });

  if (forge === 'github') {
    // Unchanged GitHub pipeline: raw payload in, activity log + auto-post in parallel
    processGitHubEvent(event, deliveryId, repositoryId, payload).catch(error => {
      logger.error('Async webhook processing error:', error);
    });
    dispatchWebhookProcessor(event, payload).catch(error => {
      logger.error('Webhook post processor error:', error);
    });
    return;
  }

  // the engine (and any future forge): one normalized event drives both pipelines
  processForgeEvent(normalized, repositoryId).catch(error => {
    logger.error(`Async ${forge} webhook processing error:`, error);
  });
  dispatchWebhookProcessor(normalized.event, toGitHubCompatPayload(normalized)).catch(error => {
    logger.error(`${forge} webhook post processor error:`, error);
  });
});

/**
 * Register webhook for a repository (on whichever forge it lives on)
 * POST /api/v1/github/webhooks/register   body: { owner, repo, events?, forge? }
 */
export const registerWebhookHandler = asyncHandler(async (req: AuthRequest, res: Response) => {
  const { owner, repo, events, forge } = req.body;
  const userId = req.userId!;

  if (!owner || !repo) {
    throw Errors.badRequest('Owner and repo are required');
  }
  if (forge !== undefined && !isForgeKind(forge)) {
    throw Errors.badRequest(`forge must be github or ${RIT_FORGE}`);
  }

  const result = await registerWebhook(userId, owner, repo, events, forge);

  res.status(201).json({
    success: true,
    message: `Webhook registered for ${owner}/${repo}`,
    webhookId: result.webhookId,
    forge: result.forge
  });
});

/**
 * Deactivate webhook for a repository
 * DELETE /api/v1/github/webhooks/:owner/:repo
 */
export const deactivateWebhookHandler = asyncHandler(async (req: AuthRequest, res: Response) => {
  const { owner, repo } = req.params;
  const userId = req.userId!;

  await deactivateWebhook(userId, owner, repo);

  res.json({ success: true, message: `Webhook deactivated for ${owner}/${repo}` });
});

/**
 * Get webhook status for a repository
 * GET /api/v1/github/webhooks/:owner/:repo/status
 */
export const getWebhookStatusHandler = asyncHandler(async (req: AuthRequest, res: Response) => {
  const { owner, repo } = req.params;

  const status = await getWebhookStatus(owner, repo);

  res.json(status);
});

/**
 * Get activity timeline for a repository
 * GET /api/v1/repositories/:owner/:name/activity
 */
export const getActivityTimeline = asyncHandler(async (req: AuthRequest, res: Response) => {
  const { owner, name } = req.params;
  const { page = '1', limit = '20', eventType } = req.query;
  const forge = req.query.forge === RIT_FORGE ? RIT_FORGE : 'github';

  // Find repository (forge-aware — plan §5.4; pass ?forge=<rit-forge-key> for Rithub repos)
  const { prisma } = await import('../utils/prisma');
  const repository = await prisma.repository.findUnique({
    where: { forge_fullName: { forge, fullName: `${owner}/${name}` } }
  });

  if (!repository) {
    throw Errors.notFound('Repository');
  }

  // Fail-closed: a private (or now-deleted) repo's activity timeline must
  // never be servable from a stale cached row (RIT-LEG, 2026-12-02).
  if (!(await isRepoPubliclyVisible(repository))) {
    throw Errors.notFound('Repository');
  }

  const activities = await getRepositoryActivity(repository.id, {
    page: parseInt(page as string),
    limit: parseInt(limit as string),
    eventType: eventType as any
  });

  res.json({
    activities,
    pagination: {
      page: parseInt(page as string),
      limit: parseInt(limit as string),
      hasMore: activities.length === parseInt(limit as string)
    }
  });
});
