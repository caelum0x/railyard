/**
 * Read-only probe of a forge adapter against a live instance.
 *
 *   npx ts-node src/scripts/forgeProbe.ts <rit-forge-key> caelum0x toolgate
 *   npx ts-node src/scripts/forgeProbe.ts github facebook react
 *
 * <rit-forge-key> is RIT_FORGE (see ../forge/types.ts).
 * Only GET endpoints are exercised; no token is required (pass FORGE_TOKEN to
 * exercise authenticated reads). Prints a compact JSON summary per call so the
 * output can be pasted as verification evidence.
 */
import { createForgeAdapter, ForgeKind, isForgeKind, RIT_FORGE } from '../forge';

async function main(): Promise<void> {
  const [, , forgeArg = RIT_FORGE, owner = 'caelum0x', repo = 'toolgate'] = process.argv;
  if (!isForgeKind(forgeArg)) {
    throw new Error(`forge must be github or ${RIT_FORGE}, got "${forgeArg}"`);
  }
  const forge: ForgeKind = forgeArg;
  const adapter = createForgeAdapter({ forge, token: process.env.FORGE_TOKEN, baseUrl: process.env.FORGE_BASE_URL });

  const out = (label: string, value: unknown) => {
    process.stdout.write(`\n== ${label}\n${JSON.stringify(value, null, 1)}\n`);
  };

  const user = await adapter.getUser(owner);
  out('getUser', { login: user.login, id: user.id, htmlUrl: user.htmlUrl, followers: user.followers });

  const repos = await adapter.listUserRepos(owner, { perPage: 50 });
  out('listUserRepos', { count: repos.length, sample: repos.slice(0, 5).map((r) => `${r.fullName} *${r.stars} ${r.defaultBranch}`) });

  const details = await adapter.getRepo(owner, repo);
  out('getRepo', {
    fullName: details.fullName,
    id: details.id,
    stars: details.stars,
    forks: details.forks,
    language: details.language,
    htmlUrl: details.htmlUrl,
    description: details.description?.slice(0, 80),
  });

  const commits = await adapter.listCommits(owner, repo, { perPage: 3 });
  out('listCommits', commits.map((c) => ({ sha: c.sha.slice(0, 7), message: c.message.slice(0, 60), login: c.author.login, date: c.date, url: c.url })));

  const languages = await adapter.getRepoLanguages(owner, repo);
  out('getRepoLanguages', languages);

  const [pulls, issues, releases] = await Promise.all([
    adapter.listPullRequests(owner, repo, { perPage: 3 }),
    adapter.listIssues(owner, repo, { perPage: 3 }),
    adapter.listReleases(owner, repo, { perPage: 3 }),
  ]);
  out('listPullRequests/listIssues/listReleases', { pulls: pulls.length, issues: issues.length, releases: releases.length });

  const repoEvents = await adapter.listRepoEvents(owner, repo, { perPage: 5 });
  out('listRepoEvents', repoEvents.map((e) => ({ id: e.id, type: e.type, actor: e.actor.login, ref: e.payload.ref, commits: e.payload.commits?.length, createdAt: e.createdAt })));

  const userEvents = await adapter.listUserEvents(owner, { perPage: 5 });
  out('listUserEvents', userEvents.map((e) => ({ id: e.id, type: e.type, repo: e.repository.fullName, ref: e.payload.ref, refType: e.payload.refType, createdAt: e.createdAt })));

  const search = await adapter.searchRepos(forge === RIT_FORGE ? 'scribase' : 'react', { limit: 3 });
  out('searchRepos', search.map((r) => `${r.fullName} *${r.stars}`));

  if (adapter.hasUserToken) {
    const me = await adapter.getAuthenticatedUser();
    out('getAuthenticatedUser', { login: me.login, id: me.id });
  }
}

main().catch((error: unknown) => {
  process.stderr.write(`forgeProbe failed: ${error instanceof Error ? error.stack ?? error.message : String(error)}\n`);
  process.exit(1);
});
