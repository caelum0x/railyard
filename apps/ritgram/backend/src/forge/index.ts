import { GitHubForgeAdapter } from './GitHubForgeAdapter';
import { RitForgeAdapter } from './RitForgeAdapter';
import { ForgeAdapter, ForgeAdapterOptions, ForgeKind, RIT_FORGE } from './types';
import { getForgeCredential } from '../services/forgeConnectionService';

export * from './types';
export { GitHubForgeAdapter } from './GitHubForgeAdapter';
export { RitForgeAdapter } from './RitForgeAdapter';
export type { RitMigrateOptions, RitMigrateResult } from './RitForgeAdapter';

/** Build an adapter for a forge, optionally bound to a per-user token. */
export function createForgeAdapter(options: ForgeAdapterOptions): ForgeAdapter {
  switch (options.forge) {
    case 'github':
      return new GitHubForgeAdapter(options.token);
    case RIT_FORGE:
      return new RitForgeAdapter(options.token, options.baseUrl);
    default:
      throw new Error(`Unsupported forge: ${String(options.forge)}`);
  }
}

/**
 * Adapter bound to the user's stored credential for that forge, or null when
 * the user has not connected it. GitHub falls back to User.githubAccessToken.
 */
export async function forgeAdapterForUser(userId: string, forge: ForgeKind): Promise<ForgeAdapter | null> {
  const cred = await getForgeCredential(userId, forge);
  if (!cred) return null;
  return createForgeAdapter({ forge, token: cred.accessToken, baseUrl: cred.baseUrl ?? undefined });
}

/** Anonymous / app-token adapter for public reads. */
export function publicForgeAdapter(forge: ForgeKind): ForgeAdapter {
  return createForgeAdapter({ forge });
}

/** Resolve which forge a stored Repository row belongs to (defaults to github). */
export function repoForge(repo: { forge?: string | null }): ForgeKind {
  return repo.forge === RIT_FORGE ? RIT_FORGE : 'github';
}
