/**
 * Periodic re-sync of our own Rithub (rithub.dev) repos into the
 * Ritgram Repository table — stars, updated_at, description, etc. stay
 * fresh without a human re-running the one-shot import script.
 *
 * Reuses `syncRitRepos()` from `services/ritSyncService.ts` (the same
 * function the CLI script `scripts/importRitRepos.ts` calls) — idempotent
 * upsert keyed on the forge-scoped unique index, so running this on a timer
 * never creates duplicates, it only refreshes existing rows and picks up
 * any newly-created public repos.
 */
import logger from '../utils/logger';
import { syncRitRepos } from '../services/ritSyncService';

/** Rithub owner(s) whose public repos we keep mirrored into Postgres. */
const RIT_SYNC_OWNERS = (process.env.RIT_SYNC_OWNERS || 'caelum0x')
  .split(',')
  .map((o) => o.trim())
  .filter(Boolean);

export async function runRitRepoSync(): Promise<void> {
  for (const owner of RIT_SYNC_OWNERS) {
    try {
      const result = await syncRitRepos(owner);
      logger.info(
        `[ritSync] ${owner}: total=${result.total} created=${result.created} updated=${result.updated} ` +
          `failed=${result.failed} removed=${result.removed} reconciled=${result.reconciled}`
      );
    } catch (error) {
      logger.error(`[ritSync] Sync failed for owner ${owner}`, error);
    }
  }
}
