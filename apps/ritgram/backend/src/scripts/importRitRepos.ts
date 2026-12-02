/**
 * One-shot CLI import of repos from our own Rithub (rithub.dev) into the
 * Ritgram Repository table.
 *
 *   npx ts-node src/scripts/importRitRepos.ts [owner=caelum0x]
 *
 * Requires RIT_FORGE_TOKEN (or FORGE_TOKEN) in .env — a token scoped
 * read:repository for the owner being synced. An unauthenticated run is no
 * longer supported: the engine's own `GET /users/{owner}/repos` silently
 * omits private repos for an anonymous caller, which is exactly the
 * 2026-12-02 RIT-LEG visibility-drift bug (see ritSyncService.ts's module
 * doc) — this script now fails loudly instead of reintroducing it.
 *
 * The actual upsert + drift-reconcile logic lives in
 * `services/ritSyncService.ts` — this script and the periodic
 * `jobs/syncRitRepos.ts` cron job both call the same `syncRitRepos()`
 * function so there's one real implementation, not two drifting copies
 * (plan §5.4).
 */
import { PrismaClient } from '@prisma/client';
import { syncRitRepos } from '../services/ritSyncService';

const prisma = new PrismaClient();

async function main(owner: string): Promise<void> {
  const result = await syncRitRepos(owner);
  console.log(`Fetched ${result.total} gitea repos for ${result.owner} from rithub.dev`);
  console.log(
    `\nDone. created=${result.created} updated=${result.updated} failed=${result.failed} ` +
      `removed=${result.removed} reconciled=${result.reconciled} total=${result.total}`
  );
  if (result.failed > 0) {
    process.exitCode = 1;
  }
}

const owner = process.argv[2] || 'caelum0x';

main(owner)
  .catch((error: unknown) => {
    process.stderr.write(`importRitRepos failed: ${error instanceof Error ? error.stack ?? error.message : String(error)}\n`);
    process.exitCode = 1;
  })
  .finally(() => prisma.$disconnect());
