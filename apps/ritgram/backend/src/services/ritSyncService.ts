/**
 * Shared Rithub repo sync logic — imports/refreshes repos from our own
 * Rithub (rithub.dev) into the Ritgram Repository table.
 *
 * This is the one real place this upsert logic lives. Both the one-shot CLI
 * script (`scripts/importRitRepos.ts`) and the periodic cron job
 * (`jobs/syncRitRepos.ts`) call `syncRitRepos()` below — no path existed
 * before this to persist forge-listed repos into Postgres (plan §5.4), and
 * now there's exactly one implementation of it, not two drifting copies.
 *
 * Idempotent: keyed on the forge-scoped unique index
 * (`forge_owner_name` / `forge_fullName`), so re-running never creates
 * duplicate rows — it only refreshes stars/forks/description/isPrivate/etc.
 * on repos that already exist.
 *
 * **Root-caused + fixed, 2026-12-02 (RIT-LEG privacy incident).** This used
 * to fall back to the public, token-less forge adapter (an anonymous,
 * unauthenticated call) whenever `RIT_FORGE_TOKEN`/`FORGE_TOKEN` was unset —
 * true in every environment this was checked in. The forge engine's own
 * `GET /users/{owner}/repos` only includes private repos when the caller is
 * signed in (confirmed by reading the vendored engine's own source for that
 * route), so once a repo went private on the forge it silently vanished from this
 * listing and was never upserted again — its `isPrivate` flag in Postgres
 * stayed at whatever it was the last time the repo was still public,
 * forever. (That is exactly how `scribase-mail-studio` stayed
 * `isPrivate: false` here for weeks after going private: this job kept
 * running every 6h, kept "succeeding", and kept silently skipping it.)
 *
 * Fixed two ways:
 *   1. `syncRitRepos` now throws loudly if it cannot get an authenticated
 *      adapter instead of quietly degrading to an anonymous listing that
 *      structurally cannot see private repos — a misconfigured token is a
 *      loud startup/ops problem now, not a silent multi-week data-leak risk.
 *   2. After upserting everything the authenticated listing returns, it
 *      reconciles the other direction: any existing DB row for this owner
 *      that did **not** come back in the fresh listing gets individually
 *      re-verified (`adapter.getRepo`) rather than just left alone — if the
 *      forge 404s it, the repo is genuinely gone (marked `removed`); if the
 *      forge still has it, it's upserted with the real current data. This
 *      is what actually closes the "listing silently drops a repo" failure
 *      mode, not just the "which adapter" one.
 *
 * This is still only the periodic half of the fix — the real-time half is
 * `services/repoVisibilityGuard.ts`, which re-verifies live on every public
 * read regardless of how stale this job's last run was.
 */
import { prisma } from '../utils/prisma';
import { createForgeAdapter, ForgeAdapter, ForgeRepo } from '../forge';
import { isForgeNotFound, RIT_FORGE } from '../forge/types';
import logger from '../utils/logger';

export interface RitSyncResult {
  owner: string;
  total: number;
  created: number;
  updated: number;
  failed: number;
  /** Rows marked `removed` this run because the forge 404s on them now. */
  removed: number;
  /** Rows that existed in Postgres but were missing from the fresh listing
   *  and had to be individually re-checked (the drift-reconcile pass). */
  reconciled: number;
}

function requireAuthenticatedAdapter(): ForgeAdapter {
  const token = process.env.RIT_FORGE_TOKEN || process.env.FORGE_TOKEN;
  if (!token) {
    // Deliberately not a silent fallback to publicForgeAdapter() anymore —
    // see the module doc. An anonymous listing cannot see private repos at
    // all, so "succeeding" with one is worse than failing loudly here.
    throw new Error(
      '[ritSync] RIT_FORGE_TOKEN/FORGE_TOKEN is not set — refusing to sync with an ' +
        'unauthenticated listing, which cannot see private repos and would silently ' +
        're-introduce the 2026-12-02 visibility-drift bug. Configure a token scoped ' +
        'read:repository for the synced owner account.'
    );
  }
  return createForgeAdapter({ forge: RIT_FORGE, token });
}

/**
 * Fetch every repo for `owner` from Rithub the configured token can see and
 * upsert it into Repository (our forge discriminator), then reconcile any row this
 * owner already has that the fresh listing didn't return.
 */
export async function syncRitRepos(owner = 'caelum0x'): Promise<RitSyncResult> {
  const adapter = requireAuthenticatedAdapter();

  const repos = await listAllUserRepos(adapter, owner);
  const seenNames = new Set(repos.map((r) => r.name.toLowerCase()));

  let created = 0;
  let updated = 0;
  let failed = 0;

  for (const repo of repos) {
    try {
      const existing = await prisma.repository.findUnique({
        where: { forge_owner_name: { forge: RIT_FORGE, owner: repo.owner, name: repo.name } },
      });

      await upsertFromForgeRepo(repo);

      if (existing) {
        updated += 1;
      } else {
        created += 1;
      }
    } catch (error) {
      failed += 1;
      logger.error(`[ritSync] Failed to upsert ${repo.fullName}`, error);
    }
  }

  const { removed, reconciled } = await reconcileMissingRepos(adapter, owner, seenNames);

  return { owner, total: repos.length, created, updated, failed, removed, reconciled };
}

/**
 * The engine caps `GET /users/{owner}/repos` at 50 items per page
 * regardless of the requested `perPage` (confirmed live, 2026-12-02: a
 * 94-repo account's listing truncated at exactly 50 with `perPage: 100`
 * requested) — paginate through it properly instead of relying solely on
 * `reconcileMissingRepos` to individually re-fetch every repo past the
 * first page on every run.
 */
async function listAllUserRepos(adapter: ForgeAdapter, owner: string): Promise<ForgeRepo[]> {
  const all: ForgeRepo[] = [];
  const PAGE_SIZE = 50;
  for (let page = 1; page <= 50; page++) {
    const batch = await adapter.listUserRepos(owner, { perPage: PAGE_SIZE, page });
    all.push(...batch);
    if (batch.length < PAGE_SIZE) break;
  }
  return all;
}

/** Upsert one live forge repo into Postgres with its real current data. */
async function upsertFromForgeRepo(repo: ForgeRepo): Promise<void> {
  await prisma.repository.upsert({
    where: { forge_owner_name: { forge: RIT_FORGE, owner: repo.owner, name: repo.name } },
    create: {
      owner: repo.owner,
      name: repo.name,
      forge: RIT_FORGE,
      forgeRepoId: repo.id,
      fullName: repo.fullName,
      description: repo.description,
      stars: repo.stars,
      forks: repo.forks,
      watchers: repo.watchers,
      openIssues: repo.openIssues,
      language: repo.language,
      topics: repo.topics,
      htmlUrl: repo.htmlUrl,
      isPrivate: repo.isPrivate,
      ownerAvatar: repo.avatarUrl || null,
      lastFetched: new Date(),
      status: 'active',
    },
    update: {
      forgeRepoId: repo.id,
      description: repo.description,
      stars: repo.stars,
      forks: repo.forks,
      watchers: repo.watchers,
      openIssues: repo.openIssues,
      language: repo.language,
      topics: repo.topics,
      htmlUrl: repo.htmlUrl,
      isPrivate: repo.isPrivate,
      ownerAvatar: repo.avatarUrl || null,
      lastFetched: new Date(),
      status: 'active',
    },
  });
}

/**
 * The drift-reconcile pass: a DB row for this owner that the fresh listing
 * didn't return is NOT assumed deleted — it's individually re-checked
 * against the single-repo endpoint before anything is changed, since a
 * disappearance from the list (pagination, a transient error on the
 * listing call) is not proof the repo itself is gone.
 */
async function reconcileMissingRepos(
  adapter: ForgeAdapter,
  owner: string,
  seenNames: Set<string>
): Promise<{ removed: number; reconciled: number }> {
  const existingRows = await prisma.repository.findMany({
    where: { forge: RIT_FORGE, owner: { equals: owner, mode: 'insensitive' }, status: { not: 'removed' } },
    select: { id: true, name: true },
  });

  const missing = existingRows.filter((row) => !seenNames.has(row.name.toLowerCase()));
  let removed = 0;

  for (const row of missing) {
    try {
      const live = await adapter.getRepo(owner, row.name);
      // Still there — the listing missed it (pagination/transient gap).
      // Upsert the real current data, including the real isPrivate.
      await upsertFromForgeRepo(live);
      logger.warn(`[ritSync] reconcile: ${owner}/${row.name} was missing from the listing but still exists — re-upserted`);
    } catch (error) {
      if (isForgeNotFound(error)) {
        await prisma.repository.update({
          where: { id: row.id },
          data: { status: 'removed', isPrivate: true },
        });
        removed += 1;
        logger.warn(`[ritSync] reconcile: ${owner}/${row.name} confirmed gone on the forge — marked removed`);
      } else {
        logger.error(`[ritSync] reconcile: failed to re-check ${owner}/${row.name}`, error);
      }
    }
  }

  return { removed, reconciled: missing.length };
}
