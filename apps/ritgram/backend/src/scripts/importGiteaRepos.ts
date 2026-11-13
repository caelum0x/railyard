/**
 * One-shot CLI import of public repos from our own Gitea (git.ereboslab.com)
 * into the Ritgram Repository table.
 *
 *   npx ts-node src/scripts/importGiteaRepos.ts [owner=caelum0x]
 *
 * Public repos need no token. Set GITEA_TOKEN (or FORGE_TOKEN) in .env to
 * use an authenticated read instead (e.g. to also pick up private repos
 * the token's owner can see).
 *
 * The actual upsert logic lives in `services/giteaSyncService.ts` — this
 * script and the periodic `jobs/syncGiteaRepos.ts` cron job both call the
 * same `syncGiteaRepos()` function so there's one real implementation, not
 * two drifting copies (plan §5.4).
 */
import { PrismaClient } from '@prisma/client';
import { syncGiteaRepos } from '../services/giteaSyncService';

const prisma = new PrismaClient();

async function main(owner: string): Promise<void> {
  const result = await syncGiteaRepos(owner);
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
    process.stderr.write(`importGiteaRepos failed: ${error instanceof Error ? error.stack ?? error.message : String(error)}\n`);
    process.exitCode = 1;
  })
  .finally(() => prisma.$disconnect());
