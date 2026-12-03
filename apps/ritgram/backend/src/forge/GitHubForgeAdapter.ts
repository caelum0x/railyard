import { Octokit } from '@octokit/rest';
import {
  ForgeActivityItem,
  ForgeAdapter,
  ForgeCommit,
  ForgeHttpError,
  ForgeIssue,
  ForgePage,
  ForgePullRequest,
  ForgeRateLimit,
  ForgeRelease,
  ForgeRepo,
  ForgeSearchOptions,
  ForgeUser,
  ForgeWebhookRegistration,
  isForgeNotFound,
} from './types';

// GitHub REST payloads are loosely typed upstream; one permissive record type
// keeps the mapping code readable without sprinkling `any`.
// eslint-disable-next-line @typescript-eslint/no-explicit-any
type GitHubJson = Record<string, any>;

const GITHUB_WEB = 'https://github.com';

/**
 * GitHub adapter — the pre-existing Octokit code, moved behind ForgeAdapter.
 *
 * Mapping functions are lifted verbatim from githubService.ts and
 * githubActivityFeedService.ts so every caller that previously used those
 * services gets byte-identical output (plus the `forge` tag).
 */
export class GitHubForgeAdapter implements ForgeAdapter {
  readonly forge = 'github' as const;
  readonly baseUrl = GITHUB_WEB;
  readonly hasUserToken: boolean;

  private readonly octokit: Octokit;
  private lastRateLimit: ForgeRateLimit | null = null;

  constructor(token?: string) {
    this.hasUserToken = Boolean(token);
    this.octokit = new Octokit({
      auth: token || process.env.GITHUB_TOKEN || process.env.GITHUB_ACCESS_TOKEN,
    });
  }

  /** Escape hatch for GitHub-only features (GraphQL contributions, git trees). */
  get raw(): Octokit {
    return this.octokit;
  }

  // ---------------------------------------------------------------- identity

  async getAuthenticatedUser(): Promise<ForgeUser> {
    const { data } = await this.wrap(() => this.octokit.users.getAuthenticated());
    return this.mapUser(data);
  }

  async getUser(login: string): Promise<ForgeUser> {
    const { data } = await this.wrap(() => this.octokit.users.getByUsername({ username: login }));
    return this.mapUser(data);
  }

  // ------------------------------------------------------------ repositories

  async getRepo(owner: string, repo: string): Promise<ForgeRepo> {
    const { data } = await this.wrap(() => this.octokit.repos.get({ owner, repo }));
    return this.mapRepo(data);
  }

  async listUserRepos(login: string, page: ForgePage = {}): Promise<ForgeRepo[]> {
    const { data } = await this.wrap(() =>
      this.octokit.repos.listForUser({ username: login, per_page: page.perPage ?? 30, page: page.page ?? 1 })
    );
    return data.map((r) => this.mapRepo(r));
  }

  async listAuthenticatedUserRepos(
    page: ForgePage & { sort?: 'updated' | 'created' | 'pushed' | 'full_name' } = {}
  ): Promise<ForgeRepo[]> {
    const { data } = await this.wrap(() =>
      this.octokit.repos.listForAuthenticatedUser({
        per_page: page.perPage ?? 100,
        page: page.page ?? 1,
        ...(page.sort ? { sort: page.sort } : {}),
      })
    );
    return data.map((r) => this.mapRepo(r));
  }

  async searchRepos(query: string, options: ForgeSearchOptions = {}): Promise<ForgeRepo[]> {
    const { language, topics, minStars, sort = 'stars', limit = 30 } = options;
    let q = query;
    if (language) q += ` language:${language}`;
    (topics ?? []).forEach((topic) => {
      q += ` topic:${topic}`;
    });
    if (minStars) q += ` stars:>=${minStars}`;

    const { data } = await this.wrap(() =>
      this.octokit.search.repos({ q, sort, order: 'desc', per_page: limit })
    );
    return data.items.map((r) => this.mapRepo(r));
  }

  async getRepoLanguages(owner: string, repo: string): Promise<Record<string, number>> {
    const { data } = await this.wrap(() => this.octokit.repos.listLanguages({ owner, repo }));
    return data;
  }

  async listCommits(owner: string, repo: string, page: ForgePage = {}): Promise<ForgeCommit[]> {
    const { data } = await this.wrap(() =>
      this.octokit.repos.listCommits({ owner, repo, per_page: page.perPage ?? 10, page: page.page ?? 1 })
    );
    return data.map((commit) => ({
      sha: commit.sha,
      message: commit.commit.message.split('\n')[0],
      author: {
        name: commit.commit.author?.name,
        login: commit.author?.login,
        avatarUrl: commit.author?.avatar_url,
      },
      date: commit.commit.author?.date,
      url: commit.html_url,
    }));
  }

  async listPullRequests(owner: string, repo: string, page: ForgePage = {}): Promise<ForgePullRequest[]> {
    const { data } = await this.wrap(() =>
      this.octokit.pulls.list({ owner, repo, state: 'all', per_page: page.perPage ?? 10, page: page.page ?? 1 })
    );
    return data.map((pr) => ({
      number: pr.number,
      title: pr.title,
      state: pr.state,
      merged: pr.merged_at !== null,
      user: { login: pr.user?.login, avatarUrl: pr.user?.avatar_url },
      createdAt: pr.created_at,
      updatedAt: pr.updated_at,
      url: pr.html_url,
      additions: (pr as Record<string, unknown>).additions as number | undefined,
      deletions: (pr as Record<string, unknown>).deletions as number | undefined,
    }));
  }

  async listIssues(owner: string, repo: string, page: ForgePage = {}): Promise<ForgeIssue[]> {
    const { data } = await this.wrap(() =>
      this.octokit.issues.listForRepo({ owner, repo, state: 'all', per_page: page.perPage ?? 10, page: page.page ?? 1 })
    );
    return data
      .filter((issue) => !issue.pull_request)
      .map((issue) => ({
        number: issue.number,
        title: issue.title,
        state: issue.state,
        user: { login: issue.user?.login, avatarUrl: issue.user?.avatar_url },
        createdAt: issue.created_at,
        updatedAt: issue.updated_at,
        url: issue.html_url,
        labels: issue.labels.map((label) => (typeof label === 'string' ? label : label.name)),
      }));
  }

  async listReleases(owner: string, repo: string, page: ForgePage = {}): Promise<ForgeRelease[]> {
    const { data } = await this.wrap(() =>
      this.octokit.repos.listReleases({ owner, repo, per_page: page.perPage ?? 5, page: page.page ?? 1 })
    );
    return data.map((release) => ({
      id: release.id,
      tagName: release.tag_name,
      name: release.name,
      body: release.body?.slice(0, 500),
      prerelease: release.prerelease,
      createdAt: release.created_at,
      publishedAt: release.published_at,
      url: release.html_url,
      author: { login: release.author?.login, avatarUrl: release.author?.avatar_url },
    }));
  }

  async listStargazers(owner: string, repo: string, page: ForgePage = {}): Promise<ForgeUser[]> {
    const { data } = await this.wrap(() =>
      this.octokit.activity.listStargazersForRepo({ owner, repo, per_page: page.perPage ?? 30, page: page.page ?? 1 })
    );
    // Default Accept header returns plain user objects (no `starred_at` wrapper).
    return (data as GitHubJson[]).map((u) => this.mapUser(u));
  }

  async listForks(owner: string, repo: string, page: ForgePage = {}): Promise<ForgeRepo[]> {
    const { data } = await this.wrap(() =>
      this.octokit.repos.listForks({ owner, repo, sort: 'stargazers', per_page: page.perPage ?? 30, page: page.page ?? 1 })
    );
    return data.map((r) => this.mapRepo(r));
  }

  // ---------------------------------------------------------------- activity

  async listRepoEvents(owner: string, repo: string, page: ForgePage = {}): Promise<ForgeActivityItem[]> {
    const { data, headers } = await this.wrap(() =>
      this.octokit.activity.listRepoEvents({ owner, repo, per_page: page.perPage ?? 30, page: page.page ?? 1 })
    );
    this.updateRateLimit(headers);
    return this.formatEvents(data);
  }

  async listUserEvents(login: string, page: ForgePage = {}): Promise<ForgeActivityItem[]> {
    const { data, headers } = await this.wrap(() =>
      this.octokit.activity.listPublicEventsForUser({ username: login, per_page: page.perPage ?? 30, page: page.page ?? 1 })
    );
    this.updateRateLimit(headers);
    return this.formatEvents(data);
  }

  async listAuthenticatedUserEvents(page: ForgePage = {}): Promise<ForgeActivityItem[]> {
    const username = (await this.getAuthenticatedUser()).login;
    const { data, headers } = await this.wrap(() =>
      this.octokit.activity.listEventsForAuthenticatedUser({ username, per_page: page.perPage ?? 30, page: page.page ?? 1 })
    );
    this.updateRateLimit(headers);
    return this.formatEvents(data);
  }

  async listReceivedEvents(page: ForgePage = {}): Promise<ForgeActivityItem[]> {
    const username = (await this.getAuthenticatedUser()).login;
    const { data, headers } = await this.wrap(() =>
      this.octokit.activity.listReceivedEventsForUser({ username, per_page: page.perPage ?? 30, page: page.page ?? 1 })
    );
    this.updateRateLimit(headers);
    return this.formatEvents(data);
  }

  // ------------------------------------------------------------------ social

  async starRepo(owner: string, repo: string): Promise<boolean> {
    this.assertUserToken();
    await this.wrap(() => this.octokit.activity.starRepoForAuthenticatedUser({ owner, repo }));
    return true;
  }

  async unstarRepo(owner: string, repo: string): Promise<boolean> {
    this.assertUserToken();
    await this.wrap(() => this.octokit.activity.unstarRepoForAuthenticatedUser({ owner, repo }));
    return true;
  }

  /** GitHub returns 204 when starred and 404 when not. */
  async hasStarred(owner: string, repo: string): Promise<boolean> {
    this.assertUserToken();
    try {
      await this.wrap(() => this.octokit.activity.checkRepoIsStarredByAuthenticatedUser({ owner, repo }));
      return true;
    } catch (error: unknown) {
      if (isForgeNotFound(error)) return false;
      throw error;
    }
  }

  async followUser(login: string): Promise<boolean> {
    this.assertUserToken();
    await this.wrap(() => this.octokit.users.follow({ username: login }));
    return true;
  }

  async unfollowUser(login: string): Promise<boolean> {
    this.assertUserToken();
    await this.wrap(() => this.octokit.users.unfollow({ username: login }));
    return true;
  }

  async isFollowing(login: string): Promise<boolean> {
    this.assertUserToken();
    try {
      await this.wrap(() => this.octokit.users.checkPersonIsFollowedByAuthenticated({ username: login }));
      return true;
    } catch (error: unknown) {
      if (isForgeNotFound(error)) return false;
      throw error;
    }
  }

  async listAuthenticatedUserFollowers(page: ForgePage = {}): Promise<ForgeUser[]> {
    this.assertUserToken();
    const { data } = await this.wrap(() =>
      this.octokit.users.listFollowersForAuthenticatedUser({ per_page: page.perPage ?? 100, page: page.page ?? 1 })
    );
    return data.map((u) => this.mapUser(u));
  }

  // ---------------------------------------------------------------- webhooks

  /**
   * Identical request to the pre-adapter registerWebhook(): POST /repos/{o}/{r}/hooks
   * with name "web", json content type, insecure_ssl "0".
   */
  async createWebhook(
    owner: string,
    repo: string,
    targetUrl: string,
    secret: string,
    events: string[]
  ): Promise<ForgeWebhookRegistration> {
    this.assertUserToken();
    const { data } = await this.wrap(() =>
      this.octokit.repos.createWebhook({
        owner,
        repo,
        name: 'web',
        active: true,
        events,
        config: { url: targetUrl, content_type: 'json', secret, insecure_ssl: '0' },
      })
    );
    return { id: data.id, url: targetUrl, events: data.events ?? events, active: data.active };
  }

  async deleteWebhook(owner: string, repo: string, hookId: number): Promise<void> {
    this.assertUserToken();
    await this.wrap(() => this.octokit.repos.deleteWebhook({ owner, repo, hook_id: hookId }));
  }

  // -------------------------------------------------------------------- meta

  async getRateLimit(): Promise<ForgeRateLimit> {
    const { data } = await this.wrap(() => this.octokit.rateLimit.get());
    return {
      limit: data.rate.limit,
      remaining: data.rate.remaining,
      reset: new Date(data.rate.reset * 1000),
    };
  }

  getLastRateLimit(): ForgeRateLimit | null {
    return this.lastRateLimit;
  }

  // ----------------------------------------------------------------- private

  private assertUserToken(): void {
    if (!this.hasUserToken) {
      throw new Error(
        'A GitHub user access token is required for write actions. ' +
          'Construct GitHubService with the user OAuth token.'
      );
    }
  }

  /** Re-throw Octokit errors as ForgeHttpError, preserving `status` for callers that branch on 404/401/403. */
  private async wrap<T>(fn: () => Promise<T>): Promise<T> {
    try {
      return await fn();
    } catch (error: unknown) {
      const status = (error as { status?: number }).status;
      const message = (error as { message?: string }).message ?? 'GitHub request failed';
      if (typeof status === 'number') throw new ForgeHttpError('github', status, message);
      throw error;
    }
  }

  private updateRateLimit(headers: Record<string, string | number | undefined>): void {
    this.lastRateLimit = {
      remaining: parseInt(String(headers['x-ratelimit-remaining'] ?? '0'), 10),
      reset: new Date(parseInt(String(headers['x-ratelimit-reset'] ?? '0'), 10) * 1000),
      limit: parseInt(String(headers['x-ratelimit-limit'] ?? '0'), 10),
    };
  }

  private mapUser(u: GitHubJson): ForgeUser {
    return {
      forge: 'github',
      id: String(u.id),
      login: u.login,
      name: u.name ?? null,
      email: u.email ?? null,
      avatarUrl: u.avatar_url ?? '',
      htmlUrl: u.html_url ?? `${GITHUB_WEB}/${u.login}`,
      bio: u.bio ?? null,
      followers: u.followers ?? 0,
      following: u.following ?? 0,
      publicRepos: u.public_repos ?? null,
    };
  }

  private mapRepo(r: GitHubJson): ForgeRepo {
    return {
      forge: 'github',
      id: String(r.id),
      owner: r.owner?.login || '',
      name: r.name,
      fullName: r.full_name,
      description: r.description ?? null,
      stars: r.stargazers_count ?? 0,
      forks: r.forks_count ?? 0,
      watchers: r.watchers_count ?? 0,
      openIssues: r.open_issues_count ?? 0,
      language: r.language ?? null,
      topics: r.topics || [],
      avatarUrl: r.owner?.avatar_url || '',
      htmlUrl: r.html_url,
      isPrivate: r.private ?? false,
      isFork: r.fork ?? false,
      defaultBranch: r.default_branch ?? null,
      createdAt: r.created_at ?? null,
      updatedAt: r.updated_at ?? null,
      pushedAt: r.pushed_at ?? null,
      ...(r.permissions
        ? { permissions: { admin: !!r.permissions.admin, push: !!r.permissions.push, pull: !!r.permissions.pull } }
        : {}),
    };
  }

  private formatEvents(events: GitHubJson[]): ForgeActivityItem[] {
    return events.map((e) => this.formatEvent(e)).filter(Boolean) as ForgeActivityItem[];
  }

  /** Lifted from GitHubActivityFeedService.formatEvent — same output, plus forge tag. */
  private formatEvent(event: GitHubJson): ForgeActivityItem | null {
    const baseItem = {
      id: String(event.id),
      forge: 'github' as const,
      actor: {
        login: event.actor?.login || 'unknown',
        avatarUrl: event.actor?.avatar_url || '',
        url: event.actor?.url || '',
      },
      repository: {
        id: event.repo?.id || 0,
        name: event.repo?.name?.split('/')[1] || '',
        fullName: event.repo?.name || '',
        url: `${GITHUB_WEB}/${event.repo?.name}`,
      },
      createdAt: event.created_at,
      isPublic: event.public !== false,
    };
    const payload = event.payload || {};

    switch (event.type) {
      case 'PushEvent':
        return {
          ...baseItem,
          type: 'push',
          payload: {
            ref: payload.ref?.replace('refs/heads/', ''),
            size: payload.size || 0,
            commits: (payload.commits || []).slice(0, 5).map((commit: GitHubJson) => ({
              sha: commit.sha?.slice(0, 7),
              message: commit.message?.split('\n')[0] || '',
              author: commit.author?.name || commit.author?.email || 'unknown',
              url: `${GITHUB_WEB}/${event.repo?.name}/commit/${commit.sha}`,
            })),
          },
        };
      case 'PullRequestEvent':
        return {
          ...baseItem,
          type: 'pull_request',
          payload: {
            action: payload.action,
            number: payload.number || payload.pull_request?.number,
            title: payload.pull_request?.title,
            body: payload.pull_request?.body?.slice(0, 200),
            url: payload.pull_request?.html_url,
            merged: payload.pull_request?.merged,
            state: payload.pull_request?.state,
          },
        };
      case 'IssuesEvent':
        return {
          ...baseItem,
          type: 'issue',
          payload: {
            action: payload.action,
            number: payload.issue?.number,
            title: payload.issue?.title,
            body: payload.issue?.body?.slice(0, 200),
            url: payload.issue?.html_url,
            state: payload.issue?.state,
          },
        };
      case 'IssueCommentEvent':
        return {
          ...baseItem,
          type: 'issue_comment',
          payload: {
            action: payload.action,
            number: payload.issue?.number,
            title: payload.issue?.title,
            body: payload.comment?.body?.slice(0, 200),
            url: payload.comment?.html_url,
          },
        };
      case 'PullRequestReviewCommentEvent':
        return {
          ...baseItem,
          type: 'pr_review_comment',
          payload: {
            action: payload.action,
            number: payload.pull_request?.number,
            title: payload.pull_request?.title,
            body: payload.comment?.body?.slice(0, 200),
            url: payload.comment?.html_url,
          },
        };
      case 'WatchEvent':
        return { ...baseItem, type: 'star', payload: { action: payload.action } };
      case 'ForkEvent':
        return { ...baseItem, type: 'fork', payload: { url: payload.forkee?.html_url } };
      case 'ReleaseEvent':
        return {
          ...baseItem,
          type: 'release',
          payload: {
            action: payload.action,
            tagName: payload.release?.tag_name,
            title: payload.release?.name,
            body: payload.release?.body?.slice(0, 300),
            url: payload.release?.html_url,
            prerelease: payload.release?.prerelease,
          },
        };
      case 'CreateEvent':
        return { ...baseItem, type: 'create', payload: { refType: payload.ref_type, ref: payload.ref } };
      case 'DeleteEvent':
        return { ...baseItem, type: 'delete', payload: { refType: payload.ref_type, ref: payload.ref } };
      default:
        return null;
    }
  }
}
