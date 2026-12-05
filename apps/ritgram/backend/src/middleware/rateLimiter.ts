import rateLimit, { ipKeyGenerator } from 'express-rate-limit';
import { Request, Response } from 'express';
import logger from '../utils/logger';

// Custom key generator that combines IP and user ID if available
const keyGenerator = (req: Request): string => {
  const userId = (req as any).userId;
  const ip = ipKeyGenerator(req.ip || req.socket?.remoteAddress || 'unknown');
  return userId ? `${ip}-${userId}` : ip;
};

// Disable rate limiting when DISABLE_RATE_LIMIT=true so deterministic E2E flows
// (which fire many auth/interaction requests in quick succession) are not
// throttled. Production and development behavior is unchanged, and the unit
// tests that assert limiter enforcement leave this unset.
const skipInTest = (): boolean => process.env.DISABLE_RATE_LIMIT === 'true';

// Rate limit exceeded handler
const rateLimitHandler = (req: Request, res: Response) => {
  logger.warn(`Rate limit exceeded: ${req.ip} - ${req.method} ${req.path}`);
  res.status(429).json({
    error: 'Too many requests',
    message: 'Please try again later',
    retryAfter: res.getHeader('Retry-After'),
  });
};

/**
 * Authentication rate limiter
 * Strict limits for login/register to prevent brute force attacks
 */
export const authLimiter = rateLimit({
  windowMs: 15 * 60 * 1000, // 15 minutes
  max: 10, // 10 attempts per 15 minutes
  message: 'Too many authentication attempts, please try again after 15 minutes',
  standardHeaders: true,
  legacyHeaders: false,
  skip: skipInTest,
  keyGenerator,
  handler: rateLimitHandler,
  skipSuccessfulRequests: false,
});

/**
 * Password reset rate limiter
 * Very strict to prevent abuse
 */
export const passwordResetLimiter = rateLimit({
  windowMs: 60 * 60 * 1000, // 1 hour
  max: 3, // 3 attempts per hour
  message: 'Too many password reset attempts, please try again after an hour',
  standardHeaders: true,
  legacyHeaders: false,
  skip: skipInTest,
  keyGenerator: (req: Request) => {
    // Key by email + IP to prevent enumeration
    const email = req.body?.email?.toLowerCase() || '';
    const ip = ipKeyGenerator(req.ip || req.socket?.remoteAddress || 'unknown');
    return `${ip}-${email}`;
  },
  handler: (req: Request, res: Response) => {
    logger.warn(`Password reset rate limit exceeded: ${req.ip} - ${req.body?.email}`);
    res.status(429).json({
      error: 'Too many requests',
      message: 'Please try again later',
    });
  },
});

/**
 * Token refresh rate limiter
 * Moderate limits
 */
export const refreshTokenLimiter = rateLimit({
  windowMs: 15 * 60 * 1000, // 15 minutes
  max: 30, // 30 refresh attempts per 15 minutes
  message: 'Too many token refresh attempts',
  standardHeaders: true,
  legacyHeaders: false,
  skip: skipInTest,
  keyGenerator,
});

/**
 * General API rate limiter
 * More permissive for normal operations
 */
export const apiLimiter = rateLimit({
  windowMs: 60 * 1000, // 1 minute
  max: 100, // 100 requests per minute
  message: 'Too many requests, please try again later',
  standardHeaders: true,
  legacyHeaders: false,
  skip: skipInTest,
  keyGenerator,
  handler: rateLimitHandler,
});

/**
 * Upload rate limiter
 * Strict to prevent abuse and resource exhaustion
 */
export const uploadLimiter = rateLimit({
  windowMs: 60 * 1000, // 1 minute
  max: 10, // 10 uploads per minute
  message: 'Too many uploads, please try again later',
  standardHeaders: true,
  legacyHeaders: false,
  skip: skipInTest,
  keyGenerator,
  handler: rateLimitHandler,
});

/**
 * Interaction rate limiter (likes, comments, follows)
 * Moderate limits to prevent spam
 */
export const interactionLimiter = rateLimit({
  windowMs: 60 * 1000, // 1 minute
  max: 50, // 50 interactions per minute
  message: 'Too many interactions, please slow down',
  standardHeaders: true,
  legacyHeaders: false,
  skip: skipInTest,
  keyGenerator,
});

/**
 * Search rate limiter
 * Prevent search abuse and enumeration
 */
export const searchLimiter = rateLimit({
  windowMs: 60 * 1000, // 1 minute
  max: 30, // 30 searches per minute
  message: 'Too many search requests',
  standardHeaders: true,
  legacyHeaders: false,
  skip: skipInTest,
  keyGenerator,
});

/**
 * Email sending rate limiter
 * Very strict to prevent email abuse
 */
export const emailLimiter = rateLimit({
  windowMs: 60 * 60 * 1000, // 1 hour
  max: 5, // 5 emails per hour
  message: 'Too many email requests, please try again later',
  standardHeaders: true,
  legacyHeaders: false,
  skip: skipInTest,
  keyGenerator,
});

/**
 * Admin actions rate limiter
 * Moderate limits for admin operations
 */
export const adminLimiter = rateLimit({
  windowMs: 60 * 1000, // 1 minute
  max: 60, // 60 admin actions per minute
  message: 'Too many admin requests',
  standardHeaders: true,
  legacyHeaders: false,
  skip: skipInTest,
  keyGenerator,
});

/**
 * Account deletion rate limiter
 * Very strict - only allow 1 attempt per day
 */
export const accountDeletionLimiter = rateLimit({
  windowMs: 24 * 60 * 60 * 1000, // 24 hours
  max: 1, // 1 attempt per day
  message: 'Account deletion can only be attempted once per day',
  standardHeaders: true,
  legacyHeaders: false,
  skip: skipInTest,
  keyGenerator,
});

/**
 * Data export rate limiter
 * Strict to prevent resource abuse
 */
export const dataExportLimiter = rateLimit({
  windowMs: 24 * 60 * 60 * 1000, // 24 hours
  max: 3, // 3 exports per day
  message: 'Data export limit reached, please try again tomorrow',
  standardHeaders: true,
  legacyHeaders: false,
  skip: skipInTest,
  keyGenerator,
});

/**
 * "Move from GitHub" preview rate limiter
 * Public (no Ritgram login needed to look up a username), keyed by IP only —
 * protects both our own GitHub-token quota and the unauthenticated GitHub
 * per-IP quota (60/hr) behind it from being burned by one bad actor.
 */
export const githubImportPreviewLimiter = rateLimit({
  windowMs: 15 * 60 * 1000, // 15 minutes
  max: 20, // 20 lookups per 15 minutes per IP
  message: 'Too many GitHub lookups, please try again later',
  standardHeaders: true,
  legacyHeaders: false,
  skip: skipInTest,
  keyGenerator: (req: Request) => ipKeyGenerator(req.ip || req.socket?.remoteAddress || 'unknown'),
  handler: rateLimitHandler,
});

/**
 * "Move from GitHub" migration-start rate limiter
 * Each call can trigger several real the engine migrate requests, so this is
 * strict and keyed by user+IP (requires Ritgram auth already).
 */
export const githubImportStartLimiter = rateLimit({
  windowMs: 60 * 60 * 1000, // 1 hour
  max: 5, // 5 import batches per hour per account
  message: 'Too many import attempts, please try again later',
  standardHeaders: true,
  legacyHeaders: false,
  skip: skipInTest,
  keyGenerator,
  handler: rateLimitHandler,
});

/**
 * "Import your follow graph" rate limiter (Bluesky/Mastodon).
 * Each call makes several real requests to a third-party API and can
 * create many Follow rows, so this is strict and keyed by user+IP
 * (requires Ritgram auth already).
 */
export const followImportLimiter = rateLimit({
  windowMs: 60 * 60 * 1000, // 1 hour
  max: 5, // 5 import attempts per hour per account
  message: 'Too many import attempts, please try again later',
  standardHeaders: true,
  legacyHeaders: false,
  skip: skipInTest,
  keyGenerator,
  handler: rateLimitHandler,
});
