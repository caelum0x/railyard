/**
 * One-off (and re-runnable) drift audit: for every Rithub-origin
 * (`forge: 'gitea'`) Repository row Ritgram has, re-check the live forge
 * state and correct any mismatch — the same class of bug that let
 * `scribase-mail-studio` stay `isPrivate: false` for weeks after going
 * private on the forge (RIT-LEG, 2026-12-02).
 *
 *   npx ts-node src/scripts/auditRitVisibilityDrift.ts
 *
 * Requires RIT_FORGE_TOKEN (or FORGE_TOKEN) scoped to see every repo this
 * checks — in practice a token for a Rithub site admin, since this audits
 * rows across all owners, not just one synced account's own repos (unlike
 * `syncRitRepos`, which is scoped to RIT_SYNC_OWNERS).
 *
 * This is the one-shot complement to the always-on fixes: the periodic
 * `syncRitRepos` reconcile pass (services/ritSyncService.ts) and the
 * read-time fail-closed guard (services/repoVisibilityGuard.ts). Safe to
 * re-run any time as a manual sanity check.
 */
import { PrismaClient } from '@prisma/client';
import { createForgeAdapter } from '../forge';
import { isForgeNotFound } from '../forge/types';

const prisma = new PrismaClient();

interface Mismatch {
  fullName: string;
  dbIsPrivate: boolean;
  dbStatus: string;
  live: 'not_found' | 'private' | 'public';
}

async function main(): Promise<void> {
  const token = process.env.RIT_FORGE_TOKEN || process.env.FORGE_TOKEN;
  if (!token) {
    throw new Error('RIT_FORGE_TOKEN/FORGE_TOKEN is required to audit live visibility.');
  }
  const adapter = createForgeAdapter({ forge: 'gitea', token });

  const rows = await prisma.repository.findMany({
    where: { forge: 'gitea' },
    select: { id: true, owner: true, name: true, fullName: true, isPrivate: true, status: true },
  });

  const mismatches: Mismatch[] = [];

  for (const row of rows) {
    try {
      const live = await adapter.getRepo(row.owner, row.name);
      if (live.isPrivate !== row.isPrivate || row.status === 'removed') {
        mismatches.push({
          fullName: row.fullName,
          dbIsPrivate: row.isPrivate,
          dbStatus: row.status,
          live: live.isPrivate ? 'private' : 'public',
        });
        await prisma.repository.update({
          where: { id: row.id },
          data: { isPrivate: live.isPrivate, status: 'active' },
        });
      }
    } catch (error) {
      if (isForgeNotFound(error)) {
        if (row.status !== 'removed') {
          mismatches.push({ fullName: row.fullName, dbIsPrivate: row.isPrivate, dbStatus: row.status, live: 'not_found' });
          await prisma.repository.update({
            where: { id: row.id },
            data: { status: 'removed', isPrivate: true },
          });
        }
      } else {
        process.stderr.write(`audit: failed to check ${row.fullName}: ${error instanceof Error ? error.message : String(error)}\n`);
      }
    }
  }

  console.log(
    JSON.stringify(
      { totalChecked: rows.length, mismatchCount: mismatches.length, mismatches },
      null,
      2
    )
  );

  if (mismatches.length > 0) {
    process.exitCode = 1; // non-zero so a cron/CI caller notices drift was found
  }
}

main()
  .catch((error: unknown) => {
    process.stderr.write(`auditRitVisibilityDrift failed: ${error instanceof Error ? error.stack ?? error.message : String(error)}\n`);
    process.exitCode = 2;
  })
  .finally(() => prisma.$disconnect());
