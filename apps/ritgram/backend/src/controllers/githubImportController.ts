import { Response } from 'express';
import logger from '../utils/logger';
import { AuthRequest } from '../middleware/auth';
import { asyncHandler, Errors } from '../middleware/errorHandler';
import { GitHubForgeAdapter, GiteaForgeAdapter } from '../forge';
import { getForgeCredential } from '../services/forgeConnectionService';
import { syncGiteaRepos } from '../services/giteaSyncService';

/** GitHub usernames: 1-39 chars, alphanumeric or single hyphens, no leading/trailing hyphen. */
const GITHUB_USERNAME_RE = /^[a-zA-Z0-9](?:[a-zA-Z0-9-]{0,37}[a-zA-Z0-9])?$/;
/** "owner/repo" as returned by our own preview call — never free-typed by the client. */
const FULL_NAME_RE = /^[a-zA-Z0-9](?:[a-zA-Z0-9._-]{0,98}[a-zA-Z0-9])?\/[\w.-]{1,100}$/;

const MAX_REPOS_PER_BATCH = 50;

interface PreviewRepo {
  fullName: string;
  name: string;
  description: string | null;
  isPrivate: boolean;
  stars: number;
  language: string | null;
  updatedAt: string | null;
}

function parseUsername(raw: unknown): string {
  const value = typeof raw === 'string' ? raw.trim() : '';
  if (!value || !GITHUB_USERNAME_RE.test(value)) {
    throw Errors.badRequest('Enter a valid GitHub username', 'username');
  }
  return value;
}

function parseOptionalToken(raw: unknown): string | undefined {
  if (raw === undefined || raw === null || raw === '') return undefined;
  if (typeof raw !== 'string' || raw.length < 10 || raw.length > 512) {
    throw Errors.badRequest('Token looks invalid', 'token');
  }
  return raw.trim();
}

/**
 * errors thrown by GitHubForgeAdapter/Octokit can carry the request config
 * (which could echo the Authorization header back) — never forward the raw
 * error to the client or the logger, only a short message + status.
 */
function safeUpstreamMessage(error: unknown, fallback: string): { status: number; message: string } {
  const status = typeof (error as { status?: number })?.status === 'number' ? (error as { status: number }).status : 502;
  if (status === 404) return { status: 404, message: 'That GitHub user was not found' };
  if (status === 401 || status === 403) return { status: 401, message: 'GitHub rejected that token' };
  return { status: status >= 400 && status < 600 ? status : 502, message: fallback };
}

export const githubImportController = {
  /**
   * POST /api/v1/github-import/preview  { username, token? }
   * Public (no Ritgram login required) so a visitor can see what would move
   * over before creating an account. The token, if any, is used for this one
   * upstream GitHub call and is never written to a log, a response, or the
   * database — it lives only in this request's memory.
   */
  preview: asyncHandler(async (req: AuthRequest, res: Response) => {
    const username = parseUsername(req.body?.username);
    const token = parseOptionalToken(req.body?.token);

    const adapter = new GitHubForgeAdapter(token);
    let repos;
    let resolvedLogin = username;
    try {
      if (token) {
        // A token defines its own scope — list what it can actually see,
        // regardless of what the caller typed as "username".
        const me = await adapter.getAuthenticatedUser();
        resolvedLogin = me.login;
        repos = await adapter.listAuthenticatedUserRepos({ perPage: 100, sort: 'updated' });
      } else {
        repos = await adapter.listUserRepos(username, { perPage: 100 });
      }
    } catch (error: unknown) {
      const { status, message } = safeUpstreamMessage(error, 'Could not reach GitHub to list repos');
      logger.warn(`github-import preview failed for ${username}: status=${status}`);
      throw Errors.badRequest(message, status === 404 ? 'username' : 'token');
    }

    const data: PreviewRepo[] = repos
      .filter((r) => !r.isFork || token) // public anonymous preview hides forks by default to keep the list short
      .map((r) => ({
        fullName: r.fullName,
        name: r.name,
        description: r.description,
        isPrivate: r.isPrivate,
        stars: r.stars,
        language: r.language,
        updatedAt: r.updatedAt,
      }));

    res.json({ success: true, data: { username: resolvedLogin, repos: data, hasToken: Boolean(token) } });
  }),

  /**
   * POST /api/v1/github-import/start  { username, token?, repos: string[] }
   * Requires Ritgram login + an existing Rithub (Gitea) connection — the new
   * repos land under that account's own Gitea login, which is also the
   * Ritgram profile the client redirects to when this finishes. Streams
   * progress as Server-Sent Events, one per repo, so the frontend can show a
   * live checklist instead of one big spinner.
   */
  start: asyncHandler(async (req: AuthRequest, res: Response) => {
    const userId = req.userId!;
    const username = parseUsername(req.body?.username);
    const token = parseOptionalToken(req.body?.token);
    const requested = Array.isArray(req.body?.repos) ? req.body.repos : [];
    const repoFullNames: string[] = requested
      .filter((r: unknown): r is string => typeof r === 'string' && FULL_NAME_RE.test(r))
      .slice(0, MAX_REPOS_PER_BATCH);

    if (repoFullNames.length === 0) {
      throw Errors.badRequest('Select at least one repository to import', 'repos');
    }

    const cred = await getForgeCredential(userId, 'gitea');
    if (!cred || !cred.login) {
      throw Errors.badRequest(
        'Connect Rithub first (Settings → Account → Rithub) before moving repos over',
        'gitea'
      );
    }

    const gitea = new GiteaForgeAdapter(cred.accessToken, cred.baseUrl ?? undefined);

    res.writeHead(200, {
      'Content-Type': 'text/event-stream',
      'Cache-Control': 'no-cache, no-transform',
      Connection: 'keep-alive',
      'X-Accel-Buffering': 'no',
    });
    // The client may navigate away or lose its connection mid-import; keep
    // migrating in the background (each repo is already Gitea's problem once
    // requested) but stop wasting writes on a dead socket.
    let clientGone = false;
    req.on('close', () => {
      clientGone = true;
    });

    const send = (event: Record<string, unknown>) => {
      if (clientGone || res.writableEnded) return;
      try {
        res.write(`data: ${JSON.stringify(event)}\n\n`);
      } catch {
        clientGone = true;
      }
    };

    send({ type: 'start', total: repoFullNames.length });

    let migrated = 0;
    let skipped = 0;
    let failed = 0;

    for (const fullName of repoFullNames) {
      const repoName = fullName.split('/')[1];
      send({ type: 'migrating', repo: fullName });
      try {
        const result = await gitea.migrateRepo({
          cloneAddr: `https://github.com/${fullName}.git`,
          repoName,
          repoOwner: cred.login,
          authToken: token,
        });
        if (result.alreadyExisted) {
          skipped += 1;
          send({ type: 'skipped', repo: fullName, reason: 'already on Rithub', htmlUrl: result.htmlUrl });
        } else {
          migrated += 1;
          send({ type: 'migrated', repo: fullName, htmlUrl: result.htmlUrl });
        }
      } catch (error: unknown) {
        failed += 1;
        logger.error(`github-import migrate failed for ${fullName} (user ${userId}): ${(error as Error)?.message ?? 'unknown error'}`);
        send({ type: 'failed', repo: fullName, reason: 'Rithub could not import this repo' });
      }
    }

    try {
      await syncGiteaRepos(cred.login);
    } catch (error: unknown) {
      logger.error('github-import: post-migration syncGiteaRepos failed', error);
    }

    send({ type: 'done', migrated, skipped, failed, profileUrl: `/${cred.login}` });
    if (!clientGone && !res.writableEnded) res.end();
  }),
};
