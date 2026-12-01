/**
 * Forge abstraction — one interface for every git host Ritgram talks to.
 *
 * "Forge" = a code-hosting backend (GitHub.com, our own Rithub at
 * rithub.dev, later the Rust forge). Everything above this layer works
 * with the normalized shapes below and never sees Octokit or raw REST payloads.
 *
 * Verified against:
 *  - GitHub REST v3 via @octokit/rest (behavior kept identical to the pre-adapter code)
 *  - the underlying engine, 1.23.8 /api/v1 (swagger.v1.json pulled from the live instance 2026-11-13)
 */

export type ForgeKind = 'github' | 'gitea';

export const FORGE_KINDS: ReadonlyArray<ForgeKind> = ['github', 'gitea'];

export function isForgeKind(value: unknown): value is ForgeKind {
  return typeof value === 'string' && (FORGE_KINDS as ReadonlyArray<string>).includes(value);
}

/** Default public base URL per forge (used for links and the REST root). */
export const FORGE_DEFAULT_BASE_URL: Record<ForgeKind, string> = {
  github: 'https://github.com',
  gitea: process.env.RIT_BASE_URL || 'https://rithub.dev',
};

// ---------------------------------------------------------------------------
// Normalized read models
// ---------------------------------------------------------------------------

export interface ForgeUser {
  forge: ForgeKind;
  /** Stable id on the forge (numeric on both GitHub and Rithub, kept as string). */
  id: string;
  login: string;
  name: string | null;
  email: string | null;
  avatarUrl: string;
  htmlUrl: string;
  bio: string | null;
  followers: number;
  following: number;
  publicRepos: number | null;
}

export interface ForgeRepo {
  forge: ForgeKind;
  id: string;
  owner: string;
  name: string;
  fullName: string;
  description: string | null;
  stars: number;
  forks: number;
  watchers: number;
  openIssues: number;
  language: string | null;
  topics: string[];
  avatarUrl: string;
  htmlUrl: string;
  isPrivate: boolean;
  isFork: boolean;
  defaultBranch: string | null;
  createdAt: string | null;
  updatedAt: string | null;
  pushedAt: string | null;
  /** Caller's permissions when the request was authenticated. */
  permissions?: { admin: boolean; push: boolean; pull: boolean };
}

export interface ForgeCommit {
  sha: string;
  message: string;
  author: { name: string | undefined; login: string | undefined; avatarUrl: string | undefined };
  date: string | undefined;
  url: string;
}

export interface ForgePullRequest {
  number: number;
  title: string;
  state: string;
  merged: boolean;
  user: { login: string | undefined; avatarUrl: string | undefined };
  createdAt: string;
  updatedAt: string;
  url: string;
  additions: number | undefined;
  deletions: number | undefined;
}

export interface ForgeIssue {
  number: number;
  title: string;
  state: string;
  user: { login: string | undefined; avatarUrl: string | undefined };
  createdAt: string;
  updatedAt: string;
  url: string;
  labels: (string | undefined)[];
}

export interface ForgeRelease {
  id: number;
  tagName: string;
  name: string | null;
  body: string | undefined;
  prerelease: boolean;
  createdAt: string;
  publishedAt: string | null;
  url: string;
  author: { login: string | undefined; avatarUrl: string | undefined };
}

/** Activity item kinds shared by the GitHub Events API and Rithub activity feeds. */
export type ForgeActivityType =
  | 'push'
  | 'pull_request'
  | 'issue'
  | 'issue_comment'
  | 'pr_review_comment'
  | 'star'
  | 'fork'
  | 'release'
  | 'create'
  | 'delete'
  | 'watch';

/**
 * One activity entry. Shape is the pre-existing `FeedActivityItem` from the
 * GitHub-only feed, extended with `forge` so merged feeds can tag the source.
 */
export interface ForgeActivityItem {
  id: string;
  forge: ForgeKind;
  type: ForgeActivityType;
  actor: { login: string; avatarUrl: string; url: string };
  repository: { id: number; name: string; fullName: string; url: string };
  payload: {
    action?: string;
    ref?: string;
    refType?: string;
    title?: string;
    body?: string;
    number?: number;
    url?: string;
    commits?: Array<{ sha: string; message: string; author: string; url: string }>;
    size?: number;
    merged?: boolean;
    state?: string;
    tagName?: string;
    prerelease?: boolean;
  };
  createdAt: string;
  isPublic: boolean;
}

export interface ForgeRateLimit {
  limit: number;
  remaining: number;
  reset: Date;
}

export interface ForgeWebhookRegistration {
  /** Hook id on the forge. */
  id: number;
  url: string;
  events: string[];
  active: boolean;
}

export interface ForgePage {
  page?: number;
  perPage?: number;
}

export interface ForgeSearchOptions {
  language?: string;
  topics?: string[];
  minStars?: number;
  sort?: 'stars' | 'forks' | 'updated';
  limit?: number;
}

// ---------------------------------------------------------------------------
// Adapter contract
// ---------------------------------------------------------------------------

/**
 * Every method returns normalized data. Write methods require a per-user
 * token; adapters must throw a clear error when invoked without one.
 */
export interface ForgeAdapter {
  readonly forge: ForgeKind;
  /** Public web base URL, e.g. https://github.com or https://git.ereboslab.com */
  readonly baseUrl: string;
  /** True when this adapter was built with a per-user token. */
  readonly hasUserToken: boolean;

  // --- identity ---
  getAuthenticatedUser(): Promise<ForgeUser>;
  getUser(login: string): Promise<ForgeUser>;

  // --- repositories ---
  getRepo(owner: string, repo: string): Promise<ForgeRepo>;
  listUserRepos(login: string, page?: ForgePage): Promise<ForgeRepo[]>;
  listAuthenticatedUserRepos(page?: ForgePage & { sort?: 'updated' | 'created' | 'pushed' | 'full_name' }): Promise<ForgeRepo[]>;
  searchRepos(query: string, options?: ForgeSearchOptions): Promise<ForgeRepo[]>;
  getRepoLanguages(owner: string, repo: string): Promise<Record<string, number>>;
  listCommits(owner: string, repo: string, page?: ForgePage): Promise<ForgeCommit[]>;
  listPullRequests(owner: string, repo: string, page?: ForgePage): Promise<ForgePullRequest[]>;
  listIssues(owner: string, repo: string, page?: ForgePage): Promise<ForgeIssue[]>;
  listReleases(owner: string, repo: string, page?: ForgePage): Promise<ForgeRelease[]>;

  // --- activity (polled) ---
  listRepoEvents(owner: string, repo: string, page?: ForgePage): Promise<ForgeActivityItem[]>;
  listUserEvents(login: string, page?: ForgePage): Promise<ForgeActivityItem[]>;
  listAuthenticatedUserEvents(page?: ForgePage): Promise<ForgeActivityItem[]>;
  /** Events produced by people/repos the authenticated user follows. */
  listReceivedEvents(page?: ForgePage): Promise<ForgeActivityItem[]>;

  // --- social (write, user token required) ---
  starRepo(owner: string, repo: string): Promise<boolean>;
  unstarRepo(owner: string, repo: string): Promise<boolean>;
  hasStarred(owner: string, repo: string): Promise<boolean>;
  followUser(login: string): Promise<boolean>;
  unfollowUser(login: string): Promise<boolean>;
  isFollowing(login: string): Promise<boolean>;
  listAuthenticatedUserFollowers(page?: ForgePage): Promise<ForgeUser[]>;

  // --- webhooks (write, user token required) ---
  createWebhook(owner: string, repo: string, targetUrl: string, secret: string, events: string[]): Promise<ForgeWebhookRegistration>;
  deleteWebhook(owner: string, repo: string, hookId: number): Promise<void>;

  // --- meta ---
  getRateLimit(): Promise<ForgeRateLimit>;
  /** Rate-limit snapshot from the most recent response headers, if any. */
  getLastRateLimit(): ForgeRateLimit | null;
}

export interface ForgeAdapterOptions {
  forge: ForgeKind;
  /** Per-user OAuth / personal access token. Omit for anonymous / app-level access. */
  token?: string;
  /** Override the forge base URL (Rithub only; GitHub.com is fixed). */
  baseUrl?: string;
}

/** Error with the upstream HTTP status attached, thrown by both adapters. */
export class ForgeHttpError extends Error {
  readonly status: number;
  readonly forge: ForgeKind;
  constructor(forge: ForgeKind, status: number, message: string) {
    super(message);
    this.name = 'ForgeHttpError';
    this.status = status;
    this.forge = forge;
  }
}

export function isForgeNotFound(error: unknown): boolean {
  return (
    typeof error === 'object' &&
    error !== null &&
    'status' in error &&
    (error as { status?: number }).status === 404
  );
}
