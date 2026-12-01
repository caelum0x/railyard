import { Request, Response, NextFunction } from 'express';
import crypto from 'crypto';
import { prisma } from '../utils/prisma';
import logger from '../utils/logger';
import { ForgeKind } from '../forge/types';
import { readEnvelope, signatureMatches } from '../forge/webhook/detect';
import { normalizeWebhook } from '../forge/webhook/normalize';
import { ForgeWebhookEvent } from '../forge/webhook/types';

export interface WebhookRequest extends Request {
  webhookData?: {
    /** Event name exactly as the forge sent it (kept for the legacy GitHub pipeline). */
    event: string;
    deliveryId: string;
    repoFullName: string;
    repositoryId: string;
    /** Parsed JSON payload, untouched. */
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    payload: any;
    forge: ForgeKind;
    /** One internal shape for both forges. */
    normalized: ForgeWebhookEvent;
  };
}

// eslint-disable-next-line @typescript-eslint/no-explicit-any
type Json = Record<string, any>;

/**
 * Recover the exact bytes the forge signed. The route mounts express.raw() so
 * req.body is a Buffer; if some other parser ran first (tests, legacy mounts)
 * fall back to re-serialising, which is what the GitHub-only code did before.
 */
function resolveRawBody(req: Request): { raw: Buffer; payload: Json } | { error: string } {
  if (Buffer.isBuffer(req.body)) {
    try {
      return { raw: req.body, payload: JSON.parse(req.body.toString('utf8')) as Json };
    } catch {
      return { error: 'Webhook body is not valid JSON' };
    }
  }
  if (req.body && typeof req.body === 'object') {
    return { raw: Buffer.from(JSON.stringify(req.body), 'utf8'), payload: req.body as Json };
  }
  return { error: 'Empty webhook body' };
}

/**
 * Verify an incoming webhook from GitHub OR the engine and attach the normalized
 * event. Replaces verifyGitHubWebhook (still exported below as an alias).
 */
export const verifyForgeWebhook = async (req: WebhookRequest, res: Response, next: NextFunction) => {
  try {
    const envelope = readEnvelope(req.headers);
    if ('error' in envelope) {
      logger.warn(`Forge webhook rejected: ${envelope.error}`);
      return res.status(400).json({ error: envelope.error });
    }

    const body = resolveRawBody(req);
    if ('error' in body) {
      logger.warn(`Forge webhook rejected: ${body.error}`);
      return res.status(400).json({ error: body.error });
    }
    const { raw, payload } = body;

    const repoFullName: string | undefined = payload.repository?.full_name;
    if (!repoFullName) {
      logger.warn(`${envelope.forge} webhook payload missing repository info`);
      return res.status(400).json({ error: 'Missing repository in payload' });
    }

    const repository = await prisma.repository.findUnique({
      where: { forge_fullName: { forge: envelope.forge, fullName: repoFullName } },
      include: { webhook: true },
    });

    if (!repository) {
      logger.warn(`Repository not found for webhook: ${repoFullName}`);
      return res.status(404).json({ error: 'Repository not found' });
    }
    if (!repository.webhook?.active) {
      logger.warn(`Webhook not configured or inactive for: ${repoFullName}`);
      return res.status(404).json({ error: 'Webhook not configured for this repository' });
    }
    if (repository.webhook.forge !== envelope.forge) {
      logger.warn(
        `Webhook forge mismatch for ${repoFullName}: registered=${repository.webhook.forge} delivered=${envelope.forge}`
      );
      return res.status(401).json({ error: 'Webhook forge mismatch' });
    }

    if (!signatureMatches(raw, repository.webhook.secret, envelope.signatureHex)) {
      logger.warn(`Invalid ${envelope.forge} webhook signature for: ${repoFullName} (header ${envelope.signatureHeader})`);
      return res.status(401).json({ error: 'Invalid signature' });
    }

    const normalized = normalizeWebhook(
      envelope.forge,
      envelope.event,
      envelope.eventType,
      envelope.deliveryId,
      payload
    );

    req.webhookData = {
      event: envelope.event,
      deliveryId: envelope.deliveryId,
      repoFullName,
      repositoryId: repository.id,
      payload,
      forge: envelope.forge,
      normalized,
    };

    logger.info(`${envelope.forge} webhook verified: ${envelope.event} for ${repoFullName}`);
    next();
  } catch (error) {
    logger.error('Forge webhook verification error:', error);
    res.status(500).json({ error: 'Webhook verification failed' });
  }
};

/** Backwards-compatible name used by older imports. */
export const verifyGitHubWebhook = verifyForgeWebhook;

/** Generate a secure webhook secret (shared by both forges). */
export const generateWebhookSecret = (): string => crypto.randomBytes(32).toString('hex');
