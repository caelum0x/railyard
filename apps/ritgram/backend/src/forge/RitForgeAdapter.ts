import {
  FORGE_DEFAULT_BASE_URL,
  ForgeActivityItem,
  ForgeActivityType,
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
  RIT_FORGE,
} from './types';

// eslint-disable-next-line @typescript-eslint/no-explicit-any
type RitJson = Record<string, any>;

export interface RitMigrateOptions {
  /** Plain https clone URL on the source host, e.g. https://github.com/owner/repo.git */
  cloneAddr: string;
  repoName: string;
  /** The Rithub login that will own the new repo. */
  repoOwner: string;
  isPrivate?: boolean;
  description?: string;
  /** Source-host PAT, forwarded once for this call only; never stored by this method. */
  authToken?: string;
}

export interface RitMigrateResult {
  fullName: string;
  htmlUrl: string;
  /** True when the repo already existed under this owner (409) — treated as success. */
  alreadyExisted: boolean;
}

/**
 * Rithub forge adapter — plain fetch against `/api/v1`.
 *
 * Every path below was checked against the live instance's swagger
 * (rithub.dev/swagger.v1.json, underlying engine 1.23.8) and, for the read paths,
 * exercised against caelum0x's public repos. Field names that differ from
 * GitHub are called out inline (stars_count, compare_url, op_type, ...).
 *
 * The engine has no rate-limit API; getRateLimit() returns a synthetic unlimited
 * snapshot so callers that display quota keep working.
 */
export class RitForgeAdapter implements ForgeAdapter {
  readonly forge = RIT_FORGE;
  readonly baseUrl: string;
  readonly hasUserToken: boolean;

  private readonly apiRoot: string;
  private readonly token?: string;
  private authenticatedLogin: string | null = null;

  constructor(token?: string, baseUrl?: string) {
    this.baseUrl = (baseUrl || FORGE_DEFAULT_BASE_URL[RIT_FORGE]).replace(/\/+$/, '');
    this.apiRoot = `${this.baseUrl}/api/v1`;
    this.token = token || undefined;
    this.hasUserToken = Boolean(this.token);
  }

  // ---------------------------------------------------------------- identity

  async getAuthenticatedUser(): Promise<ForgeUser> {
    this.assertUserToken();
    const data = await this.get<RitJson>('/user');
    this.authenticatedLogin = data.login;
    return this.mapUser(data);
  }

  async getUser(login: string): Promise<ForgeUser> {
    const data = await this.get<RitJson>(`/users/${enc(login)}`);
    return this.mapUser(data);
  }

  // ------------------------------------------------------------ repositories

  async getRepo(owner: string, repo: string): Promise<ForgeRepo> {
    const data = await this.get<RitJson>(`/repos/${enc(owner)}/${enc(repo)}`);
    return this.mapRepo(data);
  }

  async listUserRepos(login: string, page: ForgePage = {}): Promise<ForgeRepo[]> {
    const data = await this.get<RitJson[]>(`/users/${enc(login)}/repos`, {
      limit: page.perPage ?? 30,
      page: page.page ?? 1,
    });
    return data.map((r) => this.mapRepo(r));
  }

  async listAuthenticatedUserRepos(
    page: ForgePage & { sort?: 'updated' | 'created' | 'pushed' | 'full_name' } = {}
  ): Promise<ForgeRepo[]> {
    this.assertUserToken();
    // GET /user/repos has no sort parameter in 1.23; sort client-side to match the GitHub call.
    const data = await this.get<RitJson[]>('/user/repos', {
      limit: page.perPage ?? 100,
      page: page.page ?? 1,
    });
    const repos = data.map((r) => this.mapRepo(r));
    if (page.sort === 'updated' || page.sort === 'pushed') {
      return [...repos].sort((a, b) => (b.updatedAt ?? '').localeCompare(a.updatedAt ?? ''));
    }
    if (page.sort === 'created') {
      return [...repos].sort((a, b) => (b.createdAt ?? '').localeCompare(a.createdAt ?? ''));
    }
    if (page.sort === 'full_name') {
      return [...repos].sort((a, b) => a.fullName.localeCompare(b.fullName));
    }
    return repos;
  }

  /**
   * GET /repos/search — the engine has no GitHub-style qualifier grammar, so
   * language/topic/minStars are applied as dedicated params or client-side.
   */
  async searchRepos(query: string, options: ForgeSearchOptions = {}): Promise<ForgeRepo[]> {
    const { topics, minStars, sort = 'stars', limit = 30 } = options;
    const sortParam = sort === 'updated' ? 'updated' : sort === 'forks' ? 'forks' : 'stars';
    const params: Record<string, string | number | boolean> = {
      q: query,
      sort: sortParam,
      order: 'desc',
      limit: Math.min(limit * (minStars ? 2 : 1), 50),
      topic: Boolean(topics && topics.length > 0 && !query),
    };
    if (topics && topics.length > 0 && !query) params.q = topics[0];
    const body = await this.get<{ ok: boolean; data: RitJson[] }>('/repos/search', params);
    let repos = (body.data ?? []).map((r) => this.mapRepo(r));
    if (options.language) {
      const lang = options.language.toLowerCase();
      repos = repos.filter((r) => (r.language ?? '').toLowerCase() === lang);
    }
    if (minStars) repos = repos.filter((r) => r.stars >= minStars);
    return repos.slice(0, limit);
  }

  async getRepoLanguages(owner: string, repo: string): Promise<Record<string, number>> {
    return this.get<Record<string, number>>(`/repos/${enc(owner)}/${enc(repo)}/languages`);
  }

  async listCommits(owner: string, repo: string, page: ForgePage = {}): Promise<ForgeCommit[]> {
    const data = await this.get<RitJson[]>(`/repos/${enc(owner)}/${enc(repo)}/commits`, {
      limit: page.perPage ?? 10,
      page: page.page ?? 1,
      stat: false,
      verification: false,
      files: false,
    });
    return data.map((c) => ({
      sha: c.sha,
      message: String(c.commit?.message ?? '').split('\n')[0],
      author: {
        name: c.commit?.author?.name,
        login: c.author?.login,
        avatarUrl: c.author?.avatar_url,
      },
      date: c.commit?.author?.date,
      url: c.html_url,
    }));
  }

  async listPullRequests(owner: string, repo: string, page: ForgePage = {}): Promise<ForgePullRequest[]> {
    const data = await this.get<RitJson[]>(`/repos/${enc(owner)}/${enc(repo)}/pulls`, {
      state: 'all',
      limit: page.perPage ?? 10,
      page: page.page ?? 1,
    });
    return data.map((pr) => ({
      number: pr.number,
      title: pr.title,
      state: pr.state,
      merged: Boolean(pr.merged) || pr.merged_at != null,
      user: { login: pr.user?.login, avatarUrl: pr.user?.avatar_url },
      createdAt: pr.created_at,
      updatedAt: pr.updated_at,
      url: pr.html_url,
      additions: pr.additions ?? undefined,
      deletions: pr.deletions ?? undefined,
    }));
  }

  async listIssues(owner: string, repo: string, page: ForgePage = {}): Promise<ForgeIssue[]> {
    // `type=issues` excludes pull requests server-side (engine-specific param).
    const data = await this.get<RitJson[]>(`/repos/${enc(owner)}/${enc(repo)}/issues`, {
      state: 'all',
      type: 'issues',
      limit: page.perPage ?? 10,
      page: page.page ?? 1,
    });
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
        labels: (issue.labels ?? []).map((l: RitJson | string) => (typeof l === 'string' ? l : l.name)),
      }));
  }

  async listReleases(owner: string, repo: string, page: ForgePage = {}): Promise<ForgeRelease[]> {
    const data = await this.get<RitJson[]>(`/repos/${enc(owner)}/${enc(repo)}/releases`, {
      limit: page.perPage ?? 5,
      page: page.page ?? 1,
    });
    return data.map((release) => ({
      id: release.id,
      tagName: release.tag_name,
      name: release.name ?? null,
      body: typeof release.body === 'string' ? release.body.slice(0, 500) : undefined,
      prerelease: Boolean(release.prerelease),
      createdAt: release.created_at,
      publishedAt: release.published_at ?? null,
      url: release.html_url,
      author: { login: release.author?.login, avatarUrl: release.author?.avatar_url },
    }));
  }

  /** GET /repos/{owner}/{repo}/stargazers — public, no token required. */
  async listStargazers(owner: string, repo: string, page: ForgePage = {}): Promise<ForgeUser[]> {
    const data = await this.get<RitJson[]>(`/repos/${enc(owner)}/${enc(repo)}/stargazers`, {
      limit: page.perPage ?? 30,
      page: page.page ?? 1,
    });
    return data.map((u) => this.mapUser(u));
  }

  /** GET /repos/{owner}/{repo}/forks — public, no token required. */
  async listForks(owner: string, repo: string, page: ForgePage = {}): Promise<ForgeRepo[]> {
    const data = await this.get<RitJson[]>(`/repos/${enc(owner)}/${enc(repo)}/forks`, {
      limit: page.perPage ?? 30,
      page: page.page ?? 1,
    });
    return data.map((r) => this.mapRepo(r));
  }

  // ---------------------------------------------------------------- activity
  // the engine exposes "activities/feeds" (the dashboard Action rows) instead of
  // GitHub's Events API. Shape verified live: {id, op_type, act_user, repo,
  // ref_name, content, created, is_private, comment_id}.

  async listRepoEvents(owner: string, repo: string, page: ForgePage = {}): Promise<ForgeActivityItem[]> {
    const data = await this.get<RitJson[]>(`/repos/${enc(owner)}/${enc(repo)}/activities/feeds`, {
      limit: page.perPage ?? 30,
      page: page.page ?? 1,
    });
    return this.formatActivities(data);
  }

  async listUserEvents(login: string, page: ForgePage = {}): Promise<ForgeActivityItem[]> {
    const data = await this.get<RitJson[]>(`/users/${enc(login)}/activities/feeds`, {
      'only-performed-by': true,
      limit: page.perPage ?? 30,
      page: page.page ?? 1,
    });
    return this.formatActivities(data);
  }

  async listAuthenticatedUserEvents(page: ForgePage = {}): Promise<ForgeActivityItem[]> {
    const login = await this.resolveAuthenticatedLogin();
    return this.listUserEvents(login, page);
  }

  /** Without only-performed-by, a user's own feed includes watched repos + followed users. */
  async listReceivedEvents(page: ForgePage = {}): Promise<ForgeActivityItem[]> {
    const login = await this.resolveAuthenticatedLogin();
    const data = await this.get<RitJson[]>(`/users/${enc(login)}/activities/feeds`, {
      limit: page.perPage ?? 30,
      page: page.page ?? 1,
    });
    return this.formatActivities(data);
  }

  // ------------------------------------------------------------------ social
  // All of these are 204 on success, 404 for "not starred / not following".

  async starRepo(owner: string, repo: string): Promise<boolean> {
    this.assertUserToken();
    await this.send('PUT', `/user/starred/${enc(owner)}/${enc(repo)}`);
    return true;
  }

  async unstarRepo(owner: string, repo: string): Promise<boolean> {
    this.assertUserToken();
    await this.send('DELETE', `/user/starred/${enc(owner)}/${enc(repo)}`);
    return true;
  }

  async hasStarred(owner: string, repo: string): Promise<boolean> {
    this.assertUserToken();
    try {
      await this.send('GET', `/user/starred/${enc(owner)}/${enc(repo)}`);
      return true;
    } catch (error: unknown) {
      if (isForgeNotFound(error)) return false;
      throw error;
    }
  }

  async followUser(login: string): Promise<boolean> {
    this.assertUserToken();
    await this.send('PUT', `/user/following/${enc(login)}`);
    return true;
  }

  async unfollowUser(login: string): Promise<boolean> {
    this.assertUserToken();
    await this.send('DELETE', `/user/following/${enc(login)}`);
    return true;
  }

  async isFollowing(login: string): Promise<boolean> {
    this.assertUserToken();
    try {
      await this.send('GET', `/user/following/${enc(login)}`);
      return true;
    } catch (error: unknown) {
      if (isForgeNotFound(error)) return false;
      throw error;
    }
  }

  async listAuthenticatedUserFollowers(page: ForgePage = {}): Promise<ForgeUser[]> {
    this.assertUserToken();
    const data = await this.get<RitJson[]>('/user/followers', {
      limit: page.perPage ?? 100,
      page: page.page ?? 1,
    });
    return data.map((u) => this.mapUser(u));
  }

  // --------------------------------------------------------------- migration

  /**
   * POST /repos/migrate — the engine's built-in "import from a remote host" API.
   * Used by the "Move from GitHub" flow: `cloneAddr` is a plain
   * `https://github.com/{owner}/{repo}.git` URL, `authToken` (GitHub PAT,
   * used once, never persisted by this method or its caller) is only sent
   * when the source repo is private. Confirmed live against the underlying engine (version 1.23.8):
   * the call blocks until the clone finishes and returns 201 with the new
   * repo — there is no separate async task to poll for small/medium repos.
   * A 409 (name already taken under this owner) is treated as "already
   * migrated", not a failure, so re-running an import is safe.
   */
  async migrateRepo(options: RitMigrateOptions): Promise<RitMigrateResult> {
    this.assertUserToken();
    const htmlUrl = `${this.baseUrl}/${enc(options.repoOwner)}/${enc(options.repoName)}`;
    try {
      const data = await this.send<RitJson>('POST', '/repos/migrate', {
        clone_addr: options.cloneAddr,
        repo_name: options.repoName,
        repo_owner: options.repoOwner,
        service: 'github',
        mirror: false,
        private: Boolean(options.isPrivate),
        description: options.description || undefined,
        wiki: true,
        issues: true,
        pull_requests: true,
        releases: true,
        labels: true,
        milestones: true,
        ...(options.authToken ? { auth_token: options.authToken } : {}),
      });
      return { fullName: data.full_name ?? `${options.repoOwner}/${options.repoName}`, htmlUrl: data.html_url ?? htmlUrl, alreadyExisted: false };
    } catch (error: unknown) {
      if (error instanceof ForgeHttpError && error.status === 409) {
        return { fullName: `${options.repoOwner}/${options.repoName}`, htmlUrl, alreadyExisted: true };
      }
      // A reverse-proxy/gateway timeout (observed live: Cloudflare 524 on a
      // slower clone) or a post-clone step failing (observed live: 500 while
      // importing wiki/issues after the repo itself had already landed) can
      // surface as an error here even though the actual git data made it
      // onto the engine. The repo can take a couple more seconds to become
      // visible after that kind of error, so retry the existence check a
      // few times before reporting a real failure.
      for (let attempt = 0; attempt < 3; attempt += 1) {
        if (attempt > 0) await sleep(2000);
        try {
          await this.getRepo(options.repoOwner, options.repoName);
          return { fullName: `${options.repoOwner}/${options.repoName}`, htmlUrl, alreadyExisted: true };
        } catch {
          // not there yet (or genuinely not there) — try again / fall through
        }
      }
      throw error;
    }
  }

  // ---------------------------------------------------------------- webhooks

  /**
   * POST /repos/{owner}/{repo}/hooks — body is CreateHookOption:
   * { type: RIT_FORGE, active, events, config: { url, content_type, secret } }.
   * `type` and `config` are required (swagger). Returns Hook { id, ... }.
   */
  async createWebhook(
    owner: string,
    repo: string,
    targetUrl: string,
    secret: string,
    events: string[]
  ): Promise<ForgeWebhookRegistration> {
    this.assertUserToken();
    const data = await this.send<RitJson>('POST', `/repos/${enc(owner)}/${enc(repo)}/hooks`, {
      type: RIT_FORGE,
      active: true,
      events: events.map(toEngineHookEvent).filter((e, i, arr) => e && arr.indexOf(e) === i) as string[],
      config: { url: targetUrl, content_type: 'json', secret },
    });
    return {
      id: Number(data.id),
      url: data.config?.url ?? targetUrl,
      events: data.events ?? events,
      active: data.active !== false,
    };
  }

  async deleteWebhook(owner: string, repo: string, hookId: number): Promise<void> {
    this.assertUserToken();
    await this.send('DELETE', `/repos/${enc(owner)}/${enc(repo)}/hooks/${hookId}`);
  }

  // -------------------------------------------------------------------- meta

  async getRateLimit(): Promise<ForgeRateLimit> {
    // The engine has no /rate_limit endpoint; report "unlimited" so UI quota widgets degrade gracefully.
    return { limit: Number.MAX_SAFE_INTEGER, remaining: Number.MAX_SAFE_INTEGER, reset: new Date() };
  }

  getLastRateLimit(): ForgeRateLimit | null {
    return null;
  }

  // ----------------------------------------------------------------- private

  private assertUserToken(): void {
    if (!this.hasUserToken) {
      throw new Error('An engine access token is required for this action. Connect Rithub in settings first.');
    }
  }

  private async resolveAuthenticatedLogin(): Promise<string> {
    if (this.authenticatedLogin) return this.authenticatedLogin;
    return (await this.getAuthenticatedUser()).login;
  }

  private headers(): Record<string, string> {
    const h: Record<string, string> = { Accept: 'application/json', 'User-Agent': 'ritgram-forge/1.0' };
    if (this.token) h.Authorization = `token ${this.token}`;
    return h;
  }

  private async get<T>(path: string, params: Record<string, string | number | boolean> = {}): Promise<T> {
    const qs = new URLSearchParams();
    Object.entries(params).forEach(([k, v]) => qs.set(k, String(v)));
    const url = `${this.apiRoot}${path}${qs.size ? `?${qs.toString()}` : ''}`;
    return this.request<T>('GET', url);
  }

  private async send<T = void>(method: 'GET' | 'PUT' | 'POST' | 'DELETE', path: string, body?: unknown): Promise<T> {
    return this.request<T>(method, `${this.apiRoot}${path}`, body);
  }

  private async request<T>(method: string, url: string, body?: unknown): Promise<T> {
    const response = await fetch(url, {
      method,
      headers: { ...this.headers(), ...(body !== undefined ? { 'Content-Type': 'application/json' } : {}) },
      body: body !== undefined ? JSON.stringify(body) : undefined,
    });
    if (!response.ok) {
      let message = `Engine call ${method} ${url} failed with ${response.status}`;
      try {
        const err = (await response.json()) as { message?: string };
        if (err?.message) message = err.message;
      } catch {
        // non-JSON error body; keep default message
      }
      throw new ForgeHttpError(RIT_FORGE, response.status, message);
    }
    if (response.status === 204) return undefined as T;
    const text = await response.text();
    return (text ? JSON.parse(text) : undefined) as T;
  }

  private mapUser(u: RitJson): ForgeUser {
    return {
      forge: RIT_FORGE,
      id: String(u.id),
      login: u.login,
      name: u.full_name || null,
      email: u.email ?? null,
      avatarUrl: u.avatar_url ?? '',
      htmlUrl: u.html_url ?? `${this.baseUrl}/${u.login}`,
      bio: u.description || null,
      followers: u.followers_count ?? 0,
      following: u.following_count ?? 0,
      publicRepos: null,
    };
  }

  private mapRepo(r: RitJson): ForgeRepo {
    return {
      forge: RIT_FORGE,
      id: String(r.id),
      owner: r.owner?.login || (typeof r.full_name === 'string' ? r.full_name.split('/')[0] : ''),
      name: r.name,
      fullName: r.full_name,
      description: r.description || null,
      stars: r.stars_count ?? 0, // GitHub: stargazers_count
      forks: r.forks_count ?? 0,
      watchers: r.watchers_count ?? 0,
      openIssues: r.open_issues_count ?? 0,
      language: r.language || null,
      topics: r.topics || [],
      avatarUrl: r.owner?.avatar_url || r.avatar_url || '',
      htmlUrl: r.html_url,
      isPrivate: r.private ?? false,
      isFork: r.fork ?? false,
      defaultBranch: r.default_branch ?? null,
      createdAt: r.created_at ?? null,
      updatedAt: r.updated_at ?? null,
      pushedAt: r.updated_at ?? null, // the engine has no pushed_at
      ...(r.permissions
        ? { permissions: { admin: !!r.permissions.admin, push: !!r.permissions.push, pull: !!r.permissions.pull } }
        : {}),
    };
  }

  private formatActivities(rows: RitJson[]): ForgeActivityItem[] {
    return rows.map((row) => this.formatActivity(row)).filter(Boolean) as ForgeActivityItem[];
  }

  /**
   * Map an engine Action row to the shared activity item.
   * op_type names from models/activities/action.go (release/v1.23).
   */
  private formatActivity(row: RitJson): ForgeActivityItem | null {
    const repo = row.repo ?? {};
    const fullName: string = repo.full_name ?? '';
    const repoUrl: string = repo.html_url ?? `${this.baseUrl}/${fullName}`;
    const base = {
      id: String(row.id),
      forge: RIT_FORGE,
      actor: {
        login: row.act_user?.login ?? 'unknown',
        avatarUrl: row.act_user?.avatar_url ?? '',
        url: row.act_user?.html_url ?? '',
      },
      repository: {
        id: Number(repo.id ?? row.repo_id ?? 0),
        name: repo.name ?? fullName.split('/')[1] ?? '',
        fullName,
        url: repoUrl,
      },
      createdAt: row.created,
      isPublic: row.is_private !== true,
    };
    const refName: string = row.ref_name ?? '';
    const branch = refName.replace('refs/heads/', '').replace('refs/tags/', '');
    const op: string = row.op_type ?? '';

    const issueLike = (type: ForgeActivityType, action: string, state?: string, merged?: boolean) => {
      const { number, title } = parseIssueContent(row.content);
      const kind = type === 'pull_request' ? 'pulls' : 'issues';
      return {
        ...base,
        type,
        payload: {
          action,
          number,
          title,
          url: number != null ? `${repoUrl}/${kind}/${number}` : repoUrl,
          ...(state ? { state } : {}),
          ...(merged !== undefined ? { merged } : {}),
        },
      } as ForgeActivityItem;
    };

    switch (op) {
      case 'commit_repo':
      case 'mirror_sync_push': {
        const push = parsePushContent(row.content);
        return {
          ...base,
          type: 'push',
          payload: {
            ref: branch,
            size: push.len,
            commits: push.commits.slice(0, 5).map((c) => ({
              sha: c.sha.slice(0, 7),
              message: c.message.split('\n')[0],
              author: c.author || 'unknown',
              url: `${repoUrl}/commit/${c.sha}`,
            })),
          },
        };
      }
      case 'create_repo':
        return { ...base, type: 'create', payload: { refType: 'repository', ref: fullName } };
      case 'push_tag':
      case 'mirror_sync_create':
        return { ...base, type: 'create', payload: { refType: refName.startsWith('refs/tags/') ? 'tag' : 'branch', ref: branch } };
      case 'delete_tag':
        return { ...base, type: 'delete', payload: { refType: 'tag', ref: branch } };
      case 'delete_branch':
      case 'mirror_sync_delete':
        return { ...base, type: 'delete', payload: { refType: 'branch', ref: branch } };
      case 'create_issue':
        return issueLike('issue', 'opened', 'open');
      case 'close_issue':
        return issueLike('issue', 'closed', 'closed');
      case 'reopen_issue':
        return issueLike('issue', 'reopened', 'open');
      case 'create_pull_request':
        return issueLike('pull_request', 'opened', 'open', false);
      case 'pull_request_ready_for_review':
        return issueLike('pull_request', 'ready_for_review', 'open', false);
      case 'merge_pull_request':
      case 'auto_merge_pull_request':
        return issueLike('pull_request', 'closed', 'closed', true);
      case 'close_pull_request':
        return issueLike('pull_request', 'closed', 'closed', false);
      case 'reopen_pull_request':
        return issueLike('pull_request', 'reopened', 'open', false);
      case 'comment_issue': {
        const { number, title } = parseIssueContent(row.content);
        return {
          ...base,
          type: 'issue_comment',
          payload: { action: 'created', number, title, url: number != null ? `${repoUrl}/issues/${number}` : repoUrl },
        };
      }
      case 'comment_pull':
      case 'approve_pull_request':
      case 'reject_pull_request':
      case 'pull_review_dismissed': {
        const { number, title } = parseIssueContent(row.content);
        return {
          ...base,
          type: 'pr_review_comment',
          payload: { action: op, number, title, url: number != null ? `${repoUrl}/pulls/${number}` : repoUrl },
        };
      }
      case 'star_repo':
        return { ...base, type: 'star', payload: { action: 'started' } };
      case 'watch_repo':
        return { ...base, type: 'watch', payload: { action: 'started' } };
      case 'publish_release':
        return {
          ...base,
          type: 'release',
          payload: {
            action: 'published',
            tagName: branch,
            title: typeof row.content === 'string' && row.content ? row.content : branch,
            url: `${repoUrl}/releases/tag/${encodeURIComponent(branch)}`,
          },
        };
      default:
        // rename_repo, transfer_repo and anything newer than 1.23 are not feed-worthy here
        return null;
    }
  }
}

/** The engine issue/PR action content is "<index>|<title>"; title may itself contain "|". */
function parseIssueContent(content: unknown): { number: number | undefined; title: string | undefined } {
  if (typeof content !== 'string' || !content) return { number: undefined, title: undefined };
  const sep = content.indexOf('|');
  if (sep === -1) return { number: Number.isNaN(Number(content)) ? undefined : Number(content), title: undefined };
  const num = Number(content.slice(0, sep));
  return { number: Number.isNaN(num) ? undefined : num, title: content.slice(sep + 1) || undefined };
}

/**
 * commit_repo content is JSON `{Commits:[{Sha1,Message,AuthorName,AuthorEmail,...}],HeadCommit,CompareURL,Len}`
 * — observed live; it can also be an empty string for imported history.
 */
function parsePushContent(content: unknown): { len: number; commits: Array<{ sha: string; message: string; author: string }> } {
  if (typeof content !== 'string' || !content.trim()) return { len: 0, commits: [] };
  try {
    const parsed = JSON.parse(content) as RitJson;
    const commits: RitJson[] = Array.isArray(parsed.Commits) ? parsed.Commits : [];
    return {
      len: Number(parsed.Len ?? commits.length) || commits.length,
      commits: commits.map((c) => ({
        sha: String(c.Sha1 ?? ''),
        message: String(c.Message ?? ''),
        author: String(c.AuthorName ?? c.AuthorEmail ?? ''),
      })),
    };
  } catch {
    return { len: 0, commits: [] };
  }
}

/**
 * GitHub hook event names → the engine hook event names (modules/webhook/type.go).
 * The engine has no "star"/"watch" webhook; those are dropped (stars arrive via polling).
 */
function toEngineHookEvent(event: string): string | null {
  switch (event) {
    case 'push':
    case 'create':
    case 'delete':
    case 'fork':
    case 'issues':
    case 'issue_comment':
    case 'pull_request':
    case 'release':
    case 'repository':
    case 'wiki':
      return event;
    case 'star':
    case 'watch':
      return null;
    default:
      return event;
  }
}

function enc(segment: string): string {
  return encodeURIComponent(segment);
}

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}
