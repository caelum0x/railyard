/**
 * Shared sanitizers for every location-bearing object that leaves the API.
 *
 * Raw latitude/longitude coordinates (Post geotags, Project location pins,
 * User home-location pins) must never reach a caller who isn't entitled to
 * them — only the human-readable place name (the model's `location` string)
 * is public. Coordinates always stay in Postgres; these helpers only strip
 * them from the outbound JSON for every viewer who isn't entitled to see
 * them.
 *
 * Use these at every controller / resolver / socket boundary that ships one
 * of these objects to a client, instead of hand-rolling a new `select` or
 * object spread, so a new endpoint can't re-leak coordinates by using Prisma
 * `include` (which returns every scalar column, including latitude and
 * longitude) instead of an explicit `select`.
 *
 * Entitlement rules (RIT-OPS location sweep, 2026-11-28):
 *  - Post: only the post's own author (`Post.userId === viewerId`).
 *  - User: only the user themselves (a home-location pin has no org/team
 *    concept — it's personal).
 *  - Project: the project's own creator (`Project.userId === viewerId`), or
 *    any member of the organization that owns the project's account
 *    (`Project.accountId -> Account.organizationId -> OrganizationMember`).
 *
 * See RIT-OPS fix(ritgram): public API never returns post coordinates
 * (2026-11-28) and the earlier PII fix e5dafe82 (2026-11-17) for the same
 * pattern applied to User secrets.
 */

import prisma from './prisma';

type LocationLike = {
  latitude?: unknown;
  longitude?: unknown;
  [key: string]: unknown;
};

/** Remove `latitude`/`longitude` from `item` unless `canSeeCoordinates` is true. */
function sanitizeLocationFields<T extends LocationLike>(item: T, canSeeCoordinates: boolean): T {
  if (!item || typeof item !== 'object') return item;
  if (canSeeCoordinates) return item;
  if (!('latitude' in item) && !('longitude' in item)) return item;
  const { latitude, longitude, ...rest } = item as Record<string, unknown>;
  return rest as T;
}

type PostLike = LocationLike & { userId?: string | null };

/**
 * Remove `latitude`/`longitude` from a single post-shaped object unless
 * `viewerId` matches the post's own author. Returns a new object (or the
 * same reference when there was nothing to strip) — never mutates `post`.
 */
export function sanitizePostLocation<T extends PostLike>(post: T, viewerId?: string | null): T {
  if (!post || typeof post !== 'object') return post;
  const canSee = Boolean(viewerId && post.userId && viewerId === post.userId);
  return sanitizeLocationFields(post, canSee);
}

/** Same as {@link sanitizePostLocation}, mapped over a list of posts. */
export function sanitizePostLocations<T extends PostLike>(posts: T[], viewerId?: string | null): T[] {
  return posts.map((post) => sanitizePostLocation(post, viewerId));
}

type UserLike = LocationLike & { id?: string | null };

/**
 * Remove `latitude`/`longitude` from a single user-shaped object unless
 * `viewerId` is that same user (a home-location pin is personal — there is
 * no org/team concept for it, unlike Project).
 */
export function sanitizeUserLocation<T extends UserLike>(user: T, viewerId?: string | null): T {
  if (!user || typeof user !== 'object') return user;
  const canSee = Boolean(viewerId && user.id && viewerId === user.id);
  return sanitizeLocationFields(user, canSee);
}

/** Same as {@link sanitizeUserLocation}, mapped over a list of users. */
export function sanitizeUserLocations<T extends UserLike>(users: T[], viewerId?: string | null): T[] {
  return users.map((user) => sanitizeUserLocation(user, viewerId));
}

type ProjectLike = LocationLike & { userId?: string | null; accountId?: string | null };

/**
 * Resolve, in one batch (no N+1), which of `accountIds` belong to an
 * organization that `viewerId` is a member of. Used to decide whether the
 * viewer may see a project's coordinates via org membership rather than
 * direct ownership.
 */
async function resolveOrgAccessibleAccountIds(
  accountIds: string[],
  viewerId?: string | null,
): Promise<Set<string>> {
  if (!viewerId || accountIds.length === 0) return new Set();

  const accounts = await prisma.account.findMany({
    where: { id: { in: accountIds }, organizationId: { not: null } },
    select: { id: true, organizationId: true },
  });
  if (accounts.length === 0) return new Set();

  const orgIds = Array.from(
    new Set(accounts.map((a) => a.organizationId).filter((id): id is string => Boolean(id))),
  );
  const memberships = await prisma.organizationMember.findMany({
    where: { userId: viewerId, organizationId: { in: orgIds } },
    select: { organizationId: true },
  });
  const memberOrgIds = new Set(memberships.map((m) => m.organizationId));

  return new Set(
    accounts
      .filter((a) => a.organizationId && memberOrgIds.has(a.organizationId))
      .map((a) => a.id),
  );
}

/**
 * Remove `latitude`/`longitude` from a list of project-shaped objects unless
 * the viewer created the project, or is a member of the organization that
 * owns the project's account. Batches the org-membership lookup across the
 * whole list instead of querying per-project.
 */
export async function sanitizeProjectLocations<T extends ProjectLike>(
  projects: T[],
  viewerId?: string | null,
): Promise<T[]> {
  const accountIds = Array.from(
    new Set(projects.map((p) => p.accountId).filter((id): id is string => Boolean(id))),
  );
  const orgAccessibleAccountIds = await resolveOrgAccessibleAccountIds(accountIds, viewerId);

  return projects.map((project) => {
    const canSee =
      Boolean(viewerId && project.userId && viewerId === project.userId) ||
      Boolean(project.accountId && orgAccessibleAccountIds.has(project.accountId));
    return sanitizeLocationFields(project, canSee);
  });
}

/** Same as {@link sanitizeProjectLocations}, for a single project. */
export async function sanitizeProjectLocation<T extends ProjectLike>(
  project: T,
  viewerId?: string | null,
): Promise<T> {
  const [result] = await sanitizeProjectLocations([project], viewerId);
  return result;
}
