/**
 * One-shot CLI import of public repos from our own Rithub (rithub.dev)
 * into the Ritgram Repository table.
 *
 *   npx ts-node src/scripts/importRitRepos.ts [owner=caelum0x]
 *
 * Public repos need no token. Set RIT_FORGE_TOKEN (or FORGE_TOKEN) in .env to
 * use an authenticated read instead (e.g. to also pick up private repos
 * the token's owner can see).
 *
 * The actual upsert logic lives in `services/ritSyncService.ts` — this
 * script and the periodic `jobs/syncRitRepos.ts` cron job both call the
 * same `syncRitRepos()` function so there's one real implementation, not
 * two drifting copies (plan §5.4).
 */
import { PrismaClient } from '@prisma/client';
import { syncRitRepos } from '../services/ritSyncService';

const prisma = new PrismaClient();

async function main(owner: string): Promise<void> {
  const result = await syncRitRepos(owner);
  console.log(`Fetched ${result.total} gitea repos for ${result.owner} from git.ereboslab.com`);
  console.log(
    `\nDone. created=${result.created} updated=${result.updated} failed=${result.failed} total=${result.total}`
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
