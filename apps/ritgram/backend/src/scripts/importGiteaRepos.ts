/**
 * One-shot import of public repos from our own Gitea (git.ereboslab.com)
 * into the Ritgram Repository table, via the existing GiteaForgeAdapter.
 *
 * No path to persist forge-listed repos into Postgres existed yet — the
 * `/api/v1/forges/:forge/repos` route (forgeController.myRepos) only reads
 * live from the forge and never writes a Repository row, and
 * repositoryService is hardcoded to forge: 'github'. This script is the
 * Gitea-side counterpart, reusing the same adapter and the same
 * forge-scoped unique key (`forge_owner_name` / `forge_fullName`,
 * plan §5.4) so rows coexist cleanly with any GitHub-origin repos.
 *
 *   npx ts-node src/scripts/importGiteaRepos.ts [owner=caelum0x]
 *
 * Public repos need no token. Set GITEA_TOKEN (or FORGE_TOKEN) in .env to
 * use an authenticated read instead (e.g. to also pick up private repos
 * the token's owner can see).
 */
import { PrismaClient } from '@prisma/client';
import { publicForgeAdapter, createForgeAdapter, ForgeRepo } from '../forge';

const prisma = new PrismaClient();

async function importGiteaRepos(owner: string): Promise<void> {
  const token = process.env.GITEA_TOKEN || process.env.FORGE_TOKEN;
  const adapter = token
    ? createForgeAdapter({ forge: 'gitea', token })
    : publicForgeAdapter('gitea');

  const repos: ForgeRepo[] = await adapter.listUserRepos(owner, { perPage: 100 });
  console.log(`Fetched ${repos.length} gitea repos for ${owner} from git.ereboslab.com`);

  let created = 0;
  let updated = 0;

  for (const repo of repos) {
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
    console.log(`${existing ? 'updated' : 'created'}: ${repo.fullName} (*${repo.stars}, ${repo.language ?? 'no-lang'})`);
  }

  console.log(`\nDone. created=${created} updated=${updated} total=${repos.length}`);
}

const owner = process.argv[2] || 'caelum0x';

importGiteaRepos(owner)
  .catch((error: unknown) => {
    process.stderr.write(`importGiteaRepos failed: ${error instanceof Error ? error.stack ?? error.message : String(error)}\n`);
    process.exitCode = 1;
  })
  .finally(() => prisma.$disconnect());
