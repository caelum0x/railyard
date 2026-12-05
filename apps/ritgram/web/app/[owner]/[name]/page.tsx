import type { Metadata } from 'next';
import { notFound } from 'next/navigation';
import Link from 'next/link';
import FollowRepoButton from './FollowRepoButton';
import { RIT_FORGE, type ForgeKind } from '@/lib/forge';
import { RITGRAM_SITE_URL, RITGRAM_DEFAULT_OG_IMAGE } from '@/lib/site-config';
import { buildRepoPath } from '@/utils/repositoryRouting';

interface Repository {
 id: string;
 name: string;
 fullName: string;
 description: string | null;
 language: string | null;
 stargazersCount: number;
 forksCount: number;
 watchersCount: number;
 topics: string[];
 readme: string | null;
 owner: {
 login: string;
 avatarUrl: string | null;
 };
}

/**
 * Raw shape of a repository row as the backend's Prisma model actually defines it
 * (backend/prisma/schema.prisma `model Repository`) and as every other repo-rendering
 * component in this app (e.g. components/RepoCard.tsx) already consumes it — a flat
 * `owner: string`, `stars`/`forks`/`watchers` with no "Count" suffix, no `readme` field
 * at all, and no nested `owner.login`/`owner.avatarUrl` object. This page used to expect
 * the GitHub REST API's own repo shape instead, which the backend never returns, so even
 * a successful fetch would throw rendering `repository.owner.login` (owner is a string,
 * not an object) and `repository.stargazersCount.toLocaleString()` (field doesn't exist).
 */
interface RawRepository {
 id: string;
 owner: string;
 name: string;
 fullName: string;
 description: string | null;
 language: string | null;
 stars: number;
 forks: number;
 watchers: number;
 topics: string[];
 ownerAvatar: string | null;
}

interface ApiResponse {
 success: boolean;
 data?: {
 repository: RawRepository;
 };
 repository?: RawRepository;
}

function toUiRepository(raw: RawRepository): Repository {
 return {
 id: raw.id,
 name: raw.name,
 fullName: raw.fullName,
 description: raw.description,
 language: raw.language,
 stargazersCount: raw.stars ?? 0,
 forksCount: raw.forks ?? 0,
 watchersCount: raw.watchers ?? 0,
 topics: raw.topics ?? [],
 // The backend's Repository model has no readme column — this page shows
 // "No README available" until a real readme source is wired in.
 readme: null,
 owner: {
 login: raw.owner,
 avatarUrl: raw.ownerAvatar ?? null,
 },
 };
}

interface RepoPostAuthor {
 id: string;
 username: string;
 avatar: string | null;
 verified?: boolean;
}

interface RepoPost {
 id: string;
 content: string | null;
 createdAt: string;
 user: RepoPostAuthor | null;
 _count?: { likes: number; comments: number };
}

/**
 * Shape returned by this app's own backend (`GET /v1/repositories/:owner/:name/
 * stargazers|forks`), which proxies through the repo's own forge adapter
 * (`backend/src/forge/types.ts` `ForgeUser`/`ForgeRepo`) instead of this page
 * calling api.github.com directly. Field names are the normalized
 * (camelCase) ones both adapters already agree on — not GitHub's raw REST
 * shape (`avatar_url`, `html_url`, `full_name`, `stargazers_count`) — so the
 * same renderer works for a GitHub-origin repo and a Rithub-origin one.
 */
interface RepoStargazer {
 id: string;
 login: string;
 avatarUrl: string;
 htmlUrl: string;
}

interface RepoFork {
 id: string;
 fullName: string;
 htmlUrl: string;
 stars: number;
 owner: string;
 avatarUrl: string;
}

/** Discriminated result so the UI can render error vs empty vs data distinctly. */
type FetchResult<T> =
 | { status: 'ok'; data: T }
 | { status: 'empty' }
 | { status: 'error' };

const LANGUAGE_COLORS: Record<string, string> = {
 TypeScript: '#3178c6',
 JavaScript: '#f1e05a',
 Python: '#3572A5',
 Rust: '#dea584',
 Go: '#00ADD8',
 Java: '#b07219',
 'C++': '#f34b7d',
 C: '#555555',
 Ruby: '#701516',
 Swift: '#F05138',
 Kotlin: '#A97BFF',
 PHP: '#4F5D95',
 'C#': '#178600',
 Shell: '#89e051',
 HTML: '#e34c26',
 CSS: '#563d7c',
 Dart: '#00B4AB',
 Scala: '#c22d40',
 Elixir: '#6e4a7e',
 Haskell: '#5e5086',
};

function getLanguageColor(language: string): string {
 return LANGUAGE_COLORS[language] ?? '#98989d';
}

/** Which forges to probe, and in what order, for a repo link with no forge hint in its URL. */
const FORGE_PROBE_ORDER: ForgeKind[] = ['github', RIT_FORGE];

interface ResolvedRepository {
 repository: Repository;
 forge: ForgeKind;
}

async function fetchRepositoryOnForge(
 owner: string,
 name: string,
 forge: ForgeKind
): Promise<Repository | null> {
 const apiUrl = process.env.NEXT_PUBLIC_API_URL ?? '';
 // Real backend route is `/api/v1/repositories/:owner/:name` (src/routes/repositories.ts) —
 // there is no `/github/` segment anywhere in that router or mounted elsewhere in
 // src/index.ts. The extra segment used to 404 on every single repo, for every
 // owner/name, which is why every repo link in the app (including the legacy
 // `/repo/<owner>/<name>` redirect target) always landed on notFound().
 const forgeQuery = forge === 'github' ? '' : `?forge=${encodeURIComponent(forge)}`;
 // NEXT_PUBLIC_API_URL already ends in `/api` (see docker-compose.yml's
 // web service args/environment, and every other call site in this app,
 // e.g. app/[owner]/ProfileClient.tsx's `${apiUrl}/v1/users/...` or
 // services/api.ts's axios baseURL) — so the path here must start with
 // `/v1/...`, not `/api/v1/...`. The extra `/api` segment this page used
 // to add built `.../api/api/v1/repositories/...`, which 404s regardless
 // of owner/name/forge (confirmed live) — the single most basic reason
 // every repo link here always landed on notFound(), underneath both the
 // stray `/github/` segment and the forge-default mismatch fixed above.
 const url = `${apiUrl}/v1/repositories/${owner}/${name}${forgeQuery}`;

 try {
 const res = await fetch(url, { next: { revalidate: 60 } });

 if (!res.ok) {
 return null;
 }

 const json: ApiResponse = await res.json();
 const raw = json.data?.repository ?? (json as unknown as { repository: RawRepository }).repository;
 return raw ? toUiRepository(raw) : null;
 } catch {
 return null;
 }
}

/**
 * Resolve a repo across forges. The backend's lookup is forge-scoped
 * (`@@unique([forge, owner, name])` in schema.prisma) and defaults to `github`
 * when the request carries no `?forge=` param — but every repo link in this app
 * (`buildRepoPath` in utils/repositoryRouting.ts) is a plain `/<owner>/<name>`
 * with no forge hint, and in production every cached repository row is on the
 * Rithub forge, not `github` (confirmed live: 0 of 265 rows are `forge:'github'`).
 * So the naive github-only fetch 404s for effectively every real repo link.
 * Try `github` first (so a repo that really is GitHub-sourced, or already
 * cached that way, needs no extra round trip), then fall back to Rithub's own
 * forge before giving up.
 */
async function fetchRepository(owner: string, name: string): Promise<ResolvedRepository | null> {
 for (const forge of FORGE_PROBE_ORDER) {
 const repository = await fetchRepositoryOnForge(owner, name, forge);
 if (repository) {
 return { repository, forge };
 }
 }
 return null;
}

async function fetchRepoPosts(
 owner: string,
 name: string,
 forge: ForgeKind
): Promise<FetchResult<RepoPost[]>> {
 const apiUrl = process.env.NEXT_PUBLIC_API_URL ?? '';
 const forgeQuery = forge === 'github' ? '' : `&forge=${encodeURIComponent(forge)}`;
 const url = `${apiUrl}/v1/repositories/${owner}/${name}/posts?limit=20${forgeQuery}`;

 try {
 const res = await fetch(url, { next: { revalidate: 30 } });
 if (!res.ok) {
 return { status: 'error' };
 }
 const json = (await res.json()) as { posts?: RepoPost[] };
 const posts = Array.isArray(json.posts) ? json.posts : [];
 return posts.length > 0 ? { status: 'ok', data: posts } : { status: 'empty' };
 } catch {
 return { status: 'error' };
 }
}

/**
 * Stargazers/forks via this app's own backend, forge-aware (RIT-PH fix,
 * 2026-12-04). Previously called `api.github.com` directly for every repo
 * regardless of forge — live-confirmed 0 of 265 cached repo rows are
 * `forge:'github'` in production, so that 404'd for effectively every real
 * repo page, always rendering the "Could not load ... from GitHub right
 * now" error state. The backend route picks the right adapter (GitHub or
 * Rithub) off the same `?forge=` param already used by `fetchRepoPosts`.
 */
async function fetchStargazers(
 owner: string,
 name: string,
 forge: ForgeKind
): Promise<FetchResult<RepoStargazer[]>> {
 const apiUrl = process.env.NEXT_PUBLIC_API_URL ?? '';
 const forgeQuery = forge === 'github' ? '' : `&forge=${encodeURIComponent(forge)}`;
 const url = `${apiUrl}/v1/repositories/${owner}/${name}/stargazers?limit=30${forgeQuery}`;
 try {
 const res = await fetch(url, { next: { revalidate: 300 } });
 if (!res.ok) {
 return { status: 'error' };
 }
 const json = (await res.json()) as { stargazers?: RepoStargazer[] };
 const users = Array.isArray(json.stargazers) ? json.stargazers : [];
 return users.length > 0 ? { status: 'ok', data: users } : { status: 'empty' };
 } catch {
 return { status: 'error' };
 }
}

async function fetchForks(
 owner: string,
 name: string,
 forge: ForgeKind
): Promise<FetchResult<RepoFork[]>> {
 const apiUrl = process.env.NEXT_PUBLIC_API_URL ?? '';
 const forgeQuery = forge === 'github' ? '' : `&forge=${encodeURIComponent(forge)}`;
 const url = `${apiUrl}/v1/repositories/${owner}/${name}/forks?limit=30${forgeQuery}`;
 try {
 const res = await fetch(url, { next: { revalidate: 300 } });
 if (!res.ok) {
 return { status: 'error' };
 }
 const json = (await res.json()) as { forks?: RepoFork[] };
 const forks = Array.isArray(json.forks) ? json.forks : [];
 return forks.length > 0 ? { status: 'ok', data: forks } : { status: 'empty' };
 } catch {
 return { status: 'error' };
 }
}

/** Longest a plain-text field goes before an ellipsis, kept well under search engines' display caps. */
function truncate(value: string, max: number): string {
 const trimmed = value.trim();
 if (trimmed.length <= max) return trimmed;
 return `${trimmed.slice(0, max - 1).trimEnd()}…`;
}

const DEFAULT_REPO_DESCRIPTION =
 'A repository shared on Ritgram, the social platform for developers.';

// Calling `notFound()` only inside the page component below used to not be
// enough: the now-deleted root `app/loading.tsx` applied to this route (no
// more specific `loading.tsx` overrode it), which made Next.js flush an
// instant 200 OK loading shell before this async component resolved,
// locking in a 200 regardless of what the deferred content later threw
// (same bug, same real fix — deleting `app/loading.tsx` — as `../page.tsx`;
// see that file's comment for the full root-cause writeup, including why
// adding `generateMetadata` alone did not fix it either). `fetchRepository`'s
// `fetch()` is memoized per request by Next.js, so resolving it here again
// below in the page component does not add a second network call.
//
// Real per-repo metadata (RIT-SEO, 2026-12-03): this used to return `{}`
// unconditionally once the repo existed, which left every repo page
// inheriting the generic "@<owner> on Ritgram | Ritgram" title/description
// from the parent `../layout.tsx` (built for the *user profile* route,
// `/[owner]`, which this route is nested under) — correct for `/<owner>`,
// wrong for every `/<owner>/<name>` repo page. Next.js merges child-page
// metadata over parent-layout metadata field by field, so returning real
// values here is enough to override the parent's title/description/OG/
// Twitter for this route specifically, with no change needed to the layout.
export async function generateMetadata({
 params,
}: {
 params: { owner: string; name: string };
}): Promise<Metadata> {
 const { owner, name } = params;
 const resolved = await fetchRepository(owner, name);
 if (!resolved) {
 notFound();
 }

 const { repository } = resolved;
 const fullName = repository.fullName || `${owner}/${name}`;
 const canonicalPath = buildRepoPath(owner, name);
 const canonicalUrl = `${RITGRAM_SITE_URL}${canonicalPath}`;

 const rawDescription = repository.description?.trim() || DEFAULT_REPO_DESCRIPTION;
 const metaDescription = truncate(rawDescription, 160);
 // Title stays short (search engines truncate well before 160 chars) —
 // the root layout's `title.template` ('%s | Ritgram') appends " | Ritgram"
 // automatically for the <title> tag, but openGraph/twitter titles are NOT
 // auto-templated by Next.js, so those two are built with the suffix
 // spelled out explicitly to match.
 const titleBase = repository.description
 ? `${fullName}: ${truncate(repository.description.trim(), 70)}`
 : fullName;
 const fullTitle = `${titleBase} | Ritgram`;

 const ogImage = {
 ...RITGRAM_DEFAULT_OG_IMAGE,
 alt: `${fullName} on Ritgram`,
 };

 return {
 title: titleBase,
 description: metaDescription,
 alternates: {
 canonical: canonicalUrl,
 // Atom feed autodiscovery (RIT idea #2, 2026-12-05) — points a feed
 // reader at this repo's own real-activity feed, not the owner's.
 types: {
 'application/atom+xml': `${canonicalUrl}/feed.xml`,
 },
 },
 openGraph: {
 type: 'website',
 url: canonicalUrl,
 siteName: 'Ritgram',
 title: fullTitle,
 description: metaDescription,
 images: [ogImage],
 },
 twitter: {
 card: 'summary_large_image',
 title: fullTitle,
 description: metaDescription,
 images: [ogImage.url],
 },
 };
}

export default async function RepoProfilePage({
 params,
}: {
 params: { owner: string; name: string };
}) {
 const { owner, name } = params;
 const resolved = await fetchRepository(owner, name);

 if (!resolved) {
 notFound();
 }

 const { repository, forge } = resolved;
 const fullName = repository.fullName || `${owner}/${name}`;

 const [posts, stargazers, forks] = await Promise.all([
 fetchRepoPosts(owner, name, forge),
 fetchStargazers(owner, name, forge),
 fetchForks(owner, name, forge),
 ]);

 const readmePreview = repository.readme
 ? repository.readme.slice(0, 600)
 : null;
 const hasMoreReadme = !!(repository.readme && repository.readme.length > 600);

 // Structured data (RIT-SEO, 2026-12-03): https://schema.org/SoftwareSourceCode —
 // the Metadata API has no field for JSON-LD, so this is rendered directly as a
 // <script type="application/ld+json"> in the page body, the standard Next.js
 // app-router pattern. `codeRepository` points at this same page's own canonical
 // URL (this app doesn't expose a separate clone/VCS URL publicly), matching what
 // every other field on this page already shows the viewer.
 const jsonLd = {
 '@context': 'https://schema.org',
 '@type': 'SoftwareSourceCode',
 name: repository.name,
 identifier: fullName,
 description: repository.description || DEFAULT_REPO_DESCRIPTION,
 codeRepository: `${RITGRAM_SITE_URL}${buildRepoPath(owner, name)}`,
 url: `${RITGRAM_SITE_URL}${buildRepoPath(owner, name)}`,
 ...(repository.language ? { programmingLanguage: repository.language } : {}),
 ...(repository.topics && repository.topics.length > 0 ? { keywords: repository.topics.join(', ') } : {}),
 author: {
 '@type': 'Person',
 name: repository.owner.login,
 url: `${RITGRAM_SITE_URL}/${encodeURIComponent(repository.owner.login)}`,
 },
 interactionStatistic: [
 {
 '@type': 'InteractionCounter',
 interactionType: 'https://schema.org/LikeAction',
 userInteractionCount: repository.stargazersCount,
 },
 {
 '@type': 'InteractionCounter',
 interactionType: 'https://schema.org/BefriendAction',
 userInteractionCount: repository.forksCount,
 },
 ],
 };

 return (
 <>
 <script
 type="application/ld+json"
 // eslint-disable-next-line react/no-danger
 dangerouslySetInnerHTML={{ __html: JSON.stringify(jsonLd) }}
 />
 <div
 style={{ backgroundColor: '#0F0F1A', minHeight: '100vh', color: '#E2E8F0' }}
 className="px-4 py-8"
 >
 <div className="mx-auto max-w-4xl">
 {/* Hero Section */}
 <div
 style={{ backgroundColor: '#1A1A2E', border: '1px solid #2D2D50' }}
 className="rounded-2xl p-6 mb-6"
 >
 {/* Owner info */}
 <div className="flex items-center gap-3 mb-4">
 <Link href={`/${owner}`} className="flex items-center gap-2 group">
 {repository.owner.avatarUrl ? (
 // Plain <img>, not next/image's <Image> — this app's avatars are served
 // from rithub.dev (Rithub's own storage) and, for GitHub-sourced data
 // below, avatars.githubusercontent.com, neither of which is in
 // next.config.js's images.remotePatterns allowlist (localhost/gitgram.app
 // only). <Image> throws at render for any host outside that list; a plain
 // <img> has no such restriction — same convention components/PostCard.tsx
 // already uses for user avatars.
 // eslint-disable-next-line @next/next/no-img-element
 <img
 src={repository.owner.avatarUrl}
 alt={`${repository.owner.login} avatar`}
 width={36}
 height={36}
 className="rounded-full ring-2 ring-transparent group-hover:ring-primary transition-all"
 />
 ) : (
 <span
 style={{ backgroundColor: '#2D2D50', width: 36, height: 36 }}
 className="rounded-full ring-2 ring-transparent group-hover:ring-primary transition-all inline-block"
 aria-hidden
 />
 )}
 <span
 style={{ color: '#A78BFA' }}
 className="text-sm font-medium hover:underline"
 >
 {repository.owner.login}
 </span>
 </Link>
 <span style={{ color: '#4B5563' }}>/</span>
 </div>

 {/* Repo name */}
 <h1 className="text-3xl font-bold mb-2" style={{ color: '#E2E8F0' }}>
 {repository.name}
 </h1>

 {/* Description */}
 {repository.description && (
 <p style={{ color: '#94A3B8' }} className="text-base mb-4 leading-relaxed">
 {repository.description}
 </p>
 )}

 {/* Stats row */}
 <div className="flex flex-wrap items-center gap-4 mb-4">
 {/* Language badge */}
 {repository.language && (
 <div className="flex items-center gap-1.5">
 <span
 style={{
 backgroundColor: getLanguageColor(repository.language),
 width: 12,
 height: 12,
 borderRadius: '50%',
 display: 'inline-block',
 flexShrink: 0,
 }}
 />
 <span style={{ color: '#CBD5E1' }} className="text-sm">
 {repository.language}
 </span>
 </div>
 )}

 {/* Stars */}
 <div className="flex items-center gap-1 text-sm" style={{ color: '#CBD5E1' }}>
 <span></span>
 <span>{repository.stargazersCount.toLocaleString()}</span>
 </div>

 {/* Forks */}
 <div className="flex items-center gap-1 text-sm" style={{ color: '#CBD5E1' }}>
 <span></span>
 <span>{repository.forksCount.toLocaleString()}</span>
 </div>

 {/* Watchers */}
 <div className="flex items-center gap-1 text-sm" style={{ color: '#CBD5E1' }}>
 <span></span>
 <span>{repository.watchersCount.toLocaleString()}</span>
 </div>
 </div>

 {/* Topics */}
 {repository.topics && repository.topics.length > 0 && (
 <div className="flex flex-wrap gap-2 mb-5">
 {repository.topics.map((topic) => (
 <span
 key={topic}
 style={{
 backgroundColor: '#2D1B69',
 color: '#C4B5FD',
 border: '1px solid #4C1D95',
 }}
 className="text-xs px-3 py-1 rounded-full font-medium"
 >
 {topic}
 </span>
 ))}
 </div>
 )}

 {/* Follow button */}
 <FollowRepoButton owner={owner} name={name} forge={forge} />
 </div>

 {/* Tabs */}
 <TabSection
 owner={owner}
 name={name}
 readmePreview={readmePreview}
 hasMoreReadme={hasMoreReadme ?? false}
 posts={posts}
 stargazers={stargazers}
 forks={forks}
 />
 </div>
 </div>
 </>
 );
}

const CARD_STYLE = { backgroundColor: '#1A1A2E', border: '1px solid #2D2D50' } as const;

function StateMessage({
 kind,
 emptyLabel,
 errorLabel,
}: {
 kind: 'empty' | 'error';
 emptyLabel: string;
 errorLabel: string;
}) {
 const isError = kind === 'error';
 return (
 <p
 style={{ color: isError ? '#F87171' : '#4B5563' }}
 className="text-sm italic"
 >
 {isError ? errorLabel : emptyLabel}
 </p>
 );
}

function GitHubUserRow({ user }: { user: RepoStargazer }) {
 return (
 <a
 href={user.htmlUrl}
 target="_blank"
 rel="noopener noreferrer"
 className="flex items-center gap-3 py-2 px-3 rounded-lg hover:bg-white/5 transition-colors"
 >
 {/* eslint-disable-next-line @next/next/no-img-element */}
 <img
 src={user.avatarUrl}
 alt={`${user.login} avatar`}
 width={32}
 height={32}
 className="rounded-full"
 />
 <span style={{ color: '#CBD5E1' }} className="text-sm font-medium">
 {user.login}
 </span>
 </a>
 );
}

function PostRow({ post }: { post: RepoPost }) {
 const author = post.user;
 const created = new Date(post.createdAt);
 const createdLabel = Number.isNaN(created.getTime())
 ? ''
 : created.toLocaleDateString(undefined, { year: 'numeric', month: 'short', day: 'numeric' });

 return (
 <div
 style={{ borderBottom: '1px solid #2D2D50' }}
 className="py-3 last:border-b-0"
 >
 <div className="flex items-center gap-2 mb-1.5">
 {author?.avatar && (
 // eslint-disable-next-line @next/next/no-img-element
 <img
 src={author.avatar}
 alt={`${author.username} avatar`}
 width={24}
 height={24}
 className="rounded-full"
 />
 )}
 <span style={{ color: '#A78BFA' }} className="text-sm font-medium">
 {author?.username ?? 'Unknown'}
 </span>
 {createdLabel && (
 <span style={{ color: '#4B5563' }} className="text-xs">
 · {createdLabel}
 </span>
 )}
 </div>
 {post.content && (
 <p style={{ color: '#CBD5E1' }} className="text-sm leading-relaxed whitespace-pre-wrap break-words">
 {post.content}
 </p>
 )}
 <div className="flex items-center gap-4 mt-2 text-xs" style={{ color: '#64748B' }}>
 <span> {post._count?.likes ?? 0}</span>
 <span> {post._count?.comments ?? 0}</span>
 </div>
 </div>
 );
}

function ForkRow({ fork }: { fork: RepoFork }) {
 return (
 <a
 href={fork.htmlUrl}
 target="_blank"
 rel="noopener noreferrer"
 className="flex items-center justify-between gap-3 py-2 px-3 rounded-lg hover:bg-white/5 transition-colors"
 >
 <div className="flex items-center gap-3 min-w-0">
 {/* eslint-disable-next-line @next/next/no-img-element */}
 <img
 src={fork.avatarUrl}
 alt={`${fork.owner} avatar`}
 width={32}
 height={32}
 className="rounded-full flex-shrink-0"
 />
 <span style={{ color: '#CBD5E1' }} className="text-sm font-medium truncate">
 {fork.fullName}
 </span>
 </div>
 <span style={{ color: '#94A3B8' }} className="text-xs flex-shrink-0">
 {fork.stars.toLocaleString()}
 </span>
 </a>
 );
}

function TabSection({
 owner,
 name,
 readmePreview,
 hasMoreReadme,
 posts,
 stargazers,
 forks,
}: {
 owner: string;
 name: string;
 readmePreview: string | null;
 hasMoreReadme: boolean;
 posts: FetchResult<RepoPost[]>;
 stargazers: FetchResult<RepoStargazer[]>;
 forks: FetchResult<RepoFork[]>;
}) {
 return (
 <div>
 {/* Tab navigation */}
 <div
 style={{ borderBottom: '1px solid #2D2D50' }}
 className="flex gap-0 mb-6 overflow-x-auto"
 >
 {(['overview', 'posts', 'stargazers', 'forks'] as const).map((tab) => (
 <a
 key={tab}
 href={tab === 'overview' ? '#overview' : `#${tab}`}
 style={{ color: '#94A3B8', borderBottom: '2px solid transparent' }}
 className="px-4 py-3 text-sm font-medium capitalize whitespace-nowrap hover:text-white transition-colors"
 >
 {tab}
 </a>
 ))}
 </div>

 {/* Overview tab */}
 <div id="overview">
 <div
 style={{ backgroundColor: '#1A1A2E', border: '1px solid #2D2D50' }}
 className="rounded-xl p-6 mb-4"
 >
 <h2 className="text-lg font-semibold mb-3" style={{ color: '#E2E8F0' }}>
 README
 </h2>
 {readmePreview ? (
 <div>
 <pre
 style={{ color: '#CBD5E1', fontFamily: 'inherit', whiteSpace: 'pre-wrap', wordBreak: 'break-word' }}
 className="text-sm leading-relaxed"
 >
 {readmePreview}
 {hasMoreReadme && '…'}
 </pre>
 {hasMoreReadme && (
 <Link
 href={`/${owner}/${name}/text/raw`}
 style={{ color: 'var(--primary)' }}
 className="text-sm mt-3 inline-block hover:underline"
 >
 View full README →
 </Link>
 )}
 </div>
 ) : (
 <p style={{ color: '#4B5563' }} className="text-sm italic">
 No README available.
 </p>
 )}
 </div>
 </div>

 {/* Posts tab */}
 <div id="posts">
 <div style={CARD_STYLE} className="rounded-xl p-6 mb-4">
 <h2 className="text-lg font-semibold mb-3" style={{ color: '#E2E8F0' }}>
 Posts
 </h2>
 {posts.status === 'ok' ? (
 <div>
 {posts.data.map((post) => (
 <PostRow key={post.id} post={post} />
 ))}
 </div>
 ) : (
 <StateMessage
 kind={posts.status}
 emptyLabel="No posts have been shared for this repository yet."
 errorLabel="Could not load posts right now. Please try again later."
 />
 )}
 </div>
 </div>

 {/* Stargazers tab */}
 <div id="stargazers">
 <div style={CARD_STYLE} className="rounded-xl p-6 mb-4">
 <h2 className="text-lg font-semibold mb-3" style={{ color: '#E2E8F0' }}>
 Stargazers
 </h2>
 {stargazers.status === 'ok' ? (
 <div className="grid grid-cols-1 sm:grid-cols-2 gap-1">
 {stargazers.data.map((user) => (
 <GitHubUserRow key={user.id} user={user} />
 ))}
 </div>
 ) : (
 <StateMessage
 kind={stargazers.status}
 emptyLabel="This repository has no stargazers yet."
 errorLabel="Could not load stargazers from GitHub right now."
 />
 )}
 </div>
 </div>

 {/* Forks tab */}
 <div id="forks">
 <div style={CARD_STYLE} className="rounded-xl p-6 mb-4">
 <h2 className="text-lg font-semibold mb-3" style={{ color: '#E2E8F0' }}>
 Forks
 </h2>
 {forks.status === 'ok' ? (
 <div className="grid grid-cols-1 gap-1">
 {forks.data.map((fork) => (
 <ForkRow key={fork.id} fork={fork} />
 ))}
 </div>
 ) : (
 <StateMessage
 kind={forks.status}
 emptyLabel="This repository has not been forked yet."
 errorLabel="Could not load forks from GitHub right now."
 />
 )}
 </div>
 </div>
 </div>
 );
}
