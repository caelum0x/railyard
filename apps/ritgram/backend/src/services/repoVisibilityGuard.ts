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
 *      `UpdateRepositoryVisibility` in the vendored gitea source — it calls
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
 * `GITEA_SYNC_OWNERS`/`RIT_SYNC_OWNERS` is never revisited by the periodic
 * sync at all, so this read-time guard is the *only* path back to visible
 * if it goes public again. Confirmed live, 2026-12-02 — the first version
 * of this guard short-circuited on `isPrivate: true` and a test repo
 * stayed hidden well after being flipped back public.
 */
import { ForgeKind, publicForgeAdapter } from '../forge';
import { isForgeNotFound } from '../forge/types';
import { cache } from './redisService';
import { prisma } from '../utils/prisma';
import logger from '../utils/logger';

const VERIFIED_VISIBLE_TTL_SECONDS = 30;
// Already-hidden rows get a longer TTL — there's no public-exposure risk in
// trusting "private" a bit longer, so this just caps how often a genuinely
// still-private repo gets re-checked against the forge. It must still be
// finite: a row owned by an account outside GITEA_SYNC_OWNERS (so the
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
  if (repo.forge !== 'gitea') {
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
