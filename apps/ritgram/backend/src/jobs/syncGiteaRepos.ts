/**
 * Periodic re-sync of our own Gitea (git.ereboslab.com) repos into the
 * Ritgram Repository table — stars, updated_at, description, etc. stay
 * fresh without a human re-running the one-shot import script.
 *
 * Reuses `syncGiteaRepos()` from `services/giteaSyncService.ts` (the same
 * function the CLI script `scripts/importGiteaRepos.ts` calls) — idempotent
 * upsert keyed on the forge-scoped unique index, so running this on a timer
 * never creates duplicates, it only refreshes existing rows and picks up
 * any newly-created public repos.
 */
import logger from '../utils/logger';
import { syncGiteaRepos } from '../services/giteaSyncService';

/** Gitea owner(s) whose public repos we keep mirrored into Postgres. */
const GITEA_SYNC_OWNERS = (process.env.GITEA_SYNC_OWNERS || 'caelum0x')
  .split(',')
  .map((o) => o.trim())
  .filter(Boolean);

export async function runGiteaRepoSync(): Promise<void> {
  for (const owner of GITEA_SYNC_OWNERS) {
    try {
      const result = await syncGiteaRepos(owner);
      logger.info(
        `[giteaSync] ${owner}: total=${result.total} created=${result.created} updated=${result.updated} failed=${result.failed}`
      );
    } catch (error) {
      logger.error(`[giteaSync] Sync failed for owner ${owner}`, error);
    }
  }
}
