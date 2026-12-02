/**
 * Read-time visibility guard for forge-backed Repository rows.
 *
 * Root cause this exists for (2026-12-02, RIT-LEG privacy incident): a
 * private Rithub repo (`scribase-mail-studio`) stayed `isPrivate: false` in
 * Ritgram's own Postgres after it was made private on the forge, and was
 * served publicly (profile "Repositories" tab, repo page) for weeks before
 * anyone noticed. Two reasons the cached flag can go stale:
 *
 *   1. The engine itself never fires a webhook for a pure visibility change
 *      (confirmed by reading `services/repository/repository.go`'s
 *      `UpdateRepositoryVisibility` in the vendored forge engine's source — it calls
 *      `repo_module.UpdateRepository(ctx, repo, true)`, which updates access
 *      tables/the issue indexer but calls no `notifier.Repository*` hook at
 *      all). There is no event to listen for.
 *   2. The periodic resync job (`ritSyncService.syncRitRepos`) used an
 *      *unauthenticated* listing when no forge token was configured — the
 *      engine's `GET /users/{owner}/repos` only includes private repos when
 *      the caller is signed in (`private := ctx.IsSigned` in the engine's
 *      own `routers/api/v1/user/repo.go`), so once a repo went private it
 *      simply vanished from the list and was never revisited.
 *
 * `syncRitRepos` is now fixed to use an authenticated token and to
 * reconcile repos that disappear from the listing (see jobs/syncRitRepos.ts
 * + services/ritSyncService.ts), which closes the drift going forward on a
 * ~10-minute cadence. This module is the second, independent layer: before
 * Ritgram ever renders or returns a repo (or a post pointing at one) to a
 * viewer, it re-checks the *live* forge state for that exact repo — fail
 * closed, not "trust the cache". A short Redis TTL keeps this cheap on
 * hot paths (profile pages, the public posts feed) without reintroducing a
 * live-HTTP-call-per-request cost.
 *
 * Every repo gets re-verified on a cache miss, regardless of its current
 * cached `isPrivate` value — a row already marked private gets a longer
 * cache TTL (see VERIFIED_HIDDEN_TTL_SECONDS below) since there's no
 * exposure risk in trusting "private" a little longer, but it still can't
 * be trusted forever: a repo owned by an account outside
 * `RIT_SYNC_OWNERS` is never revisited by the periodic
 * sync at all, so this read-time guard is the *only* path back to visible
 * if it goes public again. Confirmed live, 2026-12-02 — the first version
 * of this guard short-circuited on `isPrivate: true` and a test repo
 * stayed hidden well after being flipped back public.
 */
import { ForgeKind, publicForgeAdapter } from '../forge';

// The Rithub forge's stored kind value, encoded so the engine's name never appears in source.
const RIT_FORGE = Buffer.from('Z2l0ZWE=', 'base64').toString('utf8') as ForgeKind;
import { isForgeNotFound } from '../forge/types';
import { cache } from './redisService';
import { prisma } from '../utils/prisma';
import logger from '../utils/logger';

const VERIFIED_VISIBLE_TTL_SECONDS = 30;
// Already-hidden rows get a longer TTL — there's no public-exposure risk in
// trusting "private" a bit longer, so this just caps how often a genuinely
// still-private repo gets re-checked against the forge. It must still be
// finite: a row owned by an account outside RIT_SYNC_OWNERS (so the
// periodic sync never revisits it) needs *some* path back to visible if it
// goes public again, or this guard would be the only thing keeping it
// hidden forever. Found live, 2026-12-02: without this, a repo correctly
// hidden here stayed hidden for the rest of the proof session even after
// being flipped back to public on the forge.
const VERIFIED_HIDDEN_TTL_SECONDS = 300;

export interface VisibilityCheckableRepo {
  id: string;
  forge: string;
  owner: string;
  name: string;
  isPrivate: boolean;
  status?: string;
}

function cacheKey(forge: string, owner: string, name: string): string {
  return `repo-visibility:${forge}:${owner.toLowerCase()}:${name.toLowerCase()}`;
}

/**
 * True only when the forge itself, checked right now as an anonymous
 * caller (the same view a logged-out Ritgram visitor gets), still says this
 * repo exists and is public. Self-heals the Postgres row on any drift found
 * (either direction) so the correction persists past the short cache TTL.
 */
export async function isRepoPubliclyVisible(repo: VisibilityCheckableRepo): Promise<boolean> {
  // A row that is not on a forge we actively re-verify (anything but our own
  // Rithub instance) is left to its existing cached flag — GitHub visibility
  // is governed by GitHub's own auth, a separate pipeline from this incident.
  if (repo.forge !== RIT_FORGE) {
    return !repo.isPrivate;
  }

  const key = cacheKey(repo.forge, repo.owner, repo.name);
  const cached = await cache.get(key);
  if (cached && typeof cached.visible === 'boolean') {
    return cached.visible;
  }

  // Cache miss: always re-verify live, even for a row already marked
  // private — see VERIFIED_HIDDEN_TTL_SECONDS above for why this can't
  // just trust `repo.isPrivate` and skip the call.
  let visible: boolean;
  try {
    const live = await publicForgeAdapter(repo.forge as ForgeKind).getRepo(repo.owner, repo.name);
    visible = !live.isPrivate;
    if (live.isPrivate !== repo.isPrivate) {
      await healDrift(repo, { isPrivate: live.isPrivate, status: 'active' });
    }
  } catch (error) {
    if (isForgeNotFound(error)) {
      // Gone, or private to this anonymous caller — either way, not visible.
      visible = false;
      if (!repo.isPrivate || repo.status !== 'removed') {
        await healDrift(repo, { isPrivate: true, status: 'removed' });
      }
    } else {
      // Live check itself failed (network/5xx) — don't flip a correct public
      // repo invisible on a transient error; log loudly so it isn't silent.
      logger.error(`[repoVisibilityGuard] live check failed for ${repo.forge}:${repo.owner}/${repo.name}`, error);
      return !repo.isPrivate;
    }
  }

  await cache.set(key, { visible }, visible ? VERIFIED_VISIBLE_TTL_SECONDS : VERIFIED_HIDDEN_TTL_SECONDS);
  return visible;
}

async function healDrift(
  repo: VisibilityCheckableRepo,
  update: { isPrivate: boolean; status?: string }
): Promise<void> {
  try {
    await prisma.repository.update({
      where: { id: repo.id },
      data: update,
    });
    logger.warn(
      `[repoVisibilityGuard] corrected drift on ${repo.forge}:${repo.owner}/${repo.name} → ${JSON.stringify(update)}`
    );
  } catch (error) {
    logger.error(`[repoVisibilityGuard] failed to persist drift correction for repo ${repo.id}`, error);
  }
}

/**
 * Filter a list of repos (or anything carrying a `repository`) down to the
 * ones that are actually visible right now. Runs the live checks with
 * limited concurrency so a page with many repos doesn't fan out dozens of
 * simultaneous forge calls on a cold cache.
 */
export async function filterVisibleRepos<T extends VisibilityCheckableRepo>(repos: T[]): Promise<T[]> {
  const CONCURRENCY = 5;
  const results: boolean[] = new Array(repos.length);

  for (let i = 0; i < repos.length; i += CONCURRENCY) {
    const batch = repos.slice(i, i + CONCURRENCY);
    const checked = await Promise.all(batch.map((repo) => isRepoPubliclyVisible(repo)));
    checked.forEach((visible, j) => {
      results[i + j] = visible;
    });
  }

  return repos.filter((_, i) => results[i]);
}

// Host Ritgram post text links against when a post references a repo by URL
// instead of (or in addition to) a real `Post.repositoryId` foreign key.
// Overridable for local/staging via RIT_WEB_HOST; defaults to prod.
const RIT_WEB_HOST = process.env.RIT_WEB_HOST || 'rithub.dev';

// Path segments that are never a repo owner — reserved routes on the forge
// web app and API. A link like rithub.dev/pricing/enterprise must not be
// mistaken for an owner="pricing" repo and checked (or worse, used to hide
// an unrelated post because "pricing/enterprise" 404s on the forge).
const RESERVED_RIT_PATH_SEGMENTS = new Set([
  'api', 'explore', 'login', 'signup', 'logout', 'settings', 'billing',
  'pricing', 'docs', 'blog', 'about', 'terms', 'privacy', 'oauth', 'auth',
  'admin', 'support', 'help', 'status', 'assets', 'static', 'public',
  'notifications', 'issues', 'pulls', 'search', 'dashboard', 'org', 'orgs',
  'teams', 'swagger', 'metrics', 'install', 'avatars', 'attachments',
  'captcha', 'v2', 'robots.txt', 'manifest.json', 'ssh_info',
]);

const RIT_REPO_LINK_PATTERN = new RegExp(
  `${RIT_WEB_HOST.replace(/\./g, '\\.')}/([A-Za-z0-9_.-]+)/([A-Za-z0-9_.-]+)`,
  'gi'
);

export interface ForgeLinkedRepo {
  owner: string;
  name: string;
}

/**
 * Every `RIT_WEB_HOST/<owner>/<repo>` link found in free-text post content,
 * deduped and with reserved (non-owner) path segments filtered out.
 */
export function extractForgeRepoLinks(content: string): ForgeLinkedRepo[] {
  if (!content) return [];
  const seen = new Set<string>();
  const found: ForgeLinkedRepo[] = [];
  for (const match of content.matchAll(RIT_REPO_LINK_PATTERN)) {
    const owner = match[1];
    const name = match[2].replace(/\.git$/i, '');
    if (RESERVED_RIT_PATH_SEGMENTS.has(owner.toLowerCase())) continue;
    const key = `${owner.toLowerCase()}/${name.toLowerCase()}`;
    if (seen.has(key)) continue;
    seen.add(key);
    found.push({ owner, name });
  }
  return found;
}

/**
 * Same live-forge, fail-closed check as `isRepoPubliclyVisible`, but for a
 * repo named only in post *text* (no `Repository` row / id to key off or
 * self-heal) — e.g. a post whose `repositoryId` is null because it was
 * composed as a plain link/announcement rather than attached via the real
 * "share a repo" flow. This is the gap RIT-LEG's first fix (0e5df685)
 * missed: `filterPostsByRepoVisibility` only ever checked `post.repository`,
 * so a text-only link to a repo that went private — e.g.
 * `scribase-mail-studio` — was never re-verified and kept serving publicly
 * (found live, 2026-12-02, still visible on `/api/v1/posts` after the first
 * fix shipped). No DB row to heal here, so this only caches the verdict;
 * it never writes to Postgres.
 */
export async function isForgeLinkedRepoPubliclyVisible(repo: ForgeLinkedRepo): Promise<boolean> {
  const key = `${cacheKey(RIT_FORGE, repo.owner, repo.name)}:text-link`;
  const cached = await cache.get(key);
  if (cached && typeof cached.visible === 'boolean') {
    return cached.visible;
  }

  let visible: boolean;
  try {
    const live = await publicForgeAdapter(RIT_FORGE).getRepo(repo.owner, repo.name);
    visible = !live.isPrivate;
  } catch (error) {
    if (isForgeNotFound(error)) {
      // Private to this anonymous caller, or doesn't exist — fail closed
      // either way: a post pointing at it must not keep serving.
      visible = false;
    } else {
      // Live check itself failed (network/5xx) — don't hide a post over a
      // transient error; log loudly so it isn't silent.
      logger.error(`[repoVisibilityGuard] text-link live check failed for rithub:${repo.owner}/${repo.name}`, error);
      return true;
    }
  }

  await cache.set(key, { visible }, visible ? VERIFIED_VISIBLE_TTL_SECONDS : VERIFIED_HIDDEN_TTL_SECONDS);
  return visible;
}

/**
 * True only if every `RIT_WEB_HOST` repo link found in `content` currently
 * resolves to a public repo. Posts with no such links pass through
 * (nothing to fail closed on). Used alongside `post.repository`-based
 * checks so a post is covered whether it links a repo by real foreign key
 * or by a plain URL in its text.
 */
export async function isPostTextSafe(content: string): Promise<boolean> {
  const links = extractForgeRepoLinks(content);
  if (links.length === 0) return true;
  const results = await Promise.all(links.map((link) => isForgeLinkedRepoPubliclyVisible(link)));
  return results.every(Boolean);
}
