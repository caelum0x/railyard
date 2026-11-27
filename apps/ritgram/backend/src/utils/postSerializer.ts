/**
 * Shared sanitizer for every Post object that leaves the API.
 *
 * Post.latitude / Post.longitude (DB-only geotag coordinates attached when an
 * author tags a post with a place) must never reach a caller who is not the
 * post's own author — only the human-readable place name (Post.location),
 * the same pattern Instagram uses. Coordinates always stay in Postgres; this
 * only strips them from the outbound JSON for every other viewer.
 *
 * Use this at every controller / resolver / socket boundary that ships a
 * post object to a client, instead of hand-rolling a new `select` or object
 * spread, so a new endpoint can't re-leak coordinates by using Prisma
 * `include` (which returns every scalar column, including latitude and
 * longitude) instead of an explicit `select`.
 *
 * See RIT-OPS fix(ritgram): public API never returns post coordinates
 * (2026-11-28) and the earlier PII fix e5dafe82 (2026-11-17) for the same
 * pattern applied to User.
 */

type PostLike = {
  latitude?: unknown;
  longitude?: unknown;
  userId?: string | null;
  [key: string]: unknown;
};

/**
 * Remove `latitude`/`longitude` from a single post-shaped object unless
 * `viewerId` matches the post's own author. Returns a new object (or the
 * same reference when there was nothing to strip) — never mutates `post`.
 */
export function sanitizePostLocation<T extends PostLike>(post: T, viewerId?: string | null): T {
  if (!post || typeof post !== 'object') return post;
  if (viewerId && post.userId && viewerId === post.userId) {
    return post;
  }
  if (!('latitude' in post) && !('longitude' in post)) {
    return post;
  }
  const { latitude, longitude, ...rest } = post as Record<string, unknown>;
  return rest as T;
}

/** Same as {@link sanitizePostLocation}, mapped over a list of posts. */
export function sanitizePostLocations<T extends PostLike>(posts: T[], viewerId?: string | null): T[] {
  return posts.map((post) => sanitizePostLocation(post, viewerId));
}
