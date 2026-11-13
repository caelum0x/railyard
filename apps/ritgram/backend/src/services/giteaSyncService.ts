/**
 * Shared Gitea repo sync logic — imports/refreshes public repos from our own
 * Gitea (git.ereboslab.com) into the Ritgram Repository table.
 *
 * This is the one real place this upsert logic lives. Both the one-shot CLI
 * script (`scripts/importGiteaRepos.ts`) and the periodic cron job
 * (`jobs/syncGiteaRepos.ts`) call `syncGiteaRepos()` below — no path existed
 * before this to persist forge-listed repos into Postgres (plan §5.4), and
 * now there's exactly one implementation of it, not two drifting copies.
 *
 * Idempotent: keyed on the forge-scoped unique index
 * (`forge_owner_name` / `forge_fullName`), so re-running never creates
 * duplicate rows — it only refreshes stars/forks/description/etc. on repos
 * that already exist.
 */
import { prisma } from '../utils/prisma';
import { publicForgeAdapter, createForgeAdapter, ForgeRepo } from '../forge';
import logger from '../utils/logger';

export interface GiteaSyncResult {
  owner: string;
  total: number;
  created: number;
  updated: number;
  failed: number;
}

/**
 * Fetch every public repo for `owner` from Gitea and upsert it into
 * Repository (forge: 'gitea'). Set GITEA_TOKEN or FORGE_TOKEN in the
 * environment to also pick up private repos the token's owner can see.
 */
export async function syncGiteaRepos(owner = 'caelum0x'): Promise<GiteaSyncResult> {
  const token = process.env.GITEA_TOKEN || process.env.FORGE_TOKEN;
  const adapter = token
    ? createForgeAdapter({ forge: 'gitea', token })
    : publicForgeAdapter('gitea');

  const repos: ForgeRepo[] = await adapter.listUserRepos(owner, { perPage: 100 });

  let created = 0;
  let updated = 0;
  let failed = 0;

  for (const repo of repos) {
    try {
      const existing = await prisma.repository.findUnique({
        where: { forge_owner_name: { forge: 'gitea', owner: repo.owner, name: repo.name } },
      });

      await prisma.repository.upsert({
        where: { forge_owner_name: { forge: 'gitea', owner: repo.owner, name: repo.name } },
        create: {
          owner: repo.owner,
          name: repo.name,
          forge: 'gitea',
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
        },
      });

      if (existing) {
        updated += 1;
      } else {
        created += 1;
      }
    } catch (error) {
      failed += 1;
      logger.error(`[giteaSync] Failed to upsert ${repo.fullName}`, error);
    }
  }

  return { owner, total: repos.length, created, updated, failed };
}
