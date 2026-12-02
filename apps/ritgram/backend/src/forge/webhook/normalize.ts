import { ForgeKind, RIT_FORGE } from '../types';
import {
  ForgeWebhookCommit,
  ForgeWebhookEvent,
  ForgeWebhookEventName,
  ForgeWebhookRepository,
} from './types';

// eslint-disable-next-line @typescript-eslint/no-explicit-any
type Json = Record<string, any>;

/**
 * Normalize a GitHub or the engine webhook payload into one ForgeWebhookEvent.
 *
 * Payload field differences (the engine modules/structs/hook.go vs GitHub docs):
 *   repository.stars_count   (GitHub: stargazers_count)
 *   push.compare_url         (GitHub: compare)
 *   push.total_commits       (GitHub: n/a — commits.length)
 *   push.head_commit         (same name on both)
 *   pull_request.merged      (both; the engine omits additions/deletions/changed_files)
 *   no `star` / `watch` events on the engine (stars come from polling)
 *   the engine's event header for review events: pull_request_approved / _rejected / _comment
 */
export function normalizeWebhook(
  forge: ForgeKind,
  rawEvent: string,
  rawEventType: string | undefined,
  deliveryId: string,
  payload: Json
): ForgeWebhookEvent {
  const event = canonicalEventName(forge, rawEvent);
  const repository = normalizeRepository(forge, payload.repository ?? payload.repo ?? {});
  const sender = payload.sender ?? payload.pusher ?? {};

  const base: ForgeWebhookEvent = {
    forge,
    event,
    rawEvent,
    rawEventType,
    deliveryId,
    eventId: forge === 'github' ? deliveryId : `${forge}:${deliveryId}`,
    action: typeof payload.action === 'string' ? payload.action : undefined,
    sender: {
      login: sender.login ?? sender.username ?? 'unknown',
      avatarUrl: sender.avatar_url,
      htmlUrl: sender.html_url,
    },
    repository,
    receivedAt: new Date(),
    raw: payload,
  };

  switch (event) {
    case 'push':
      return { ...base, push: normalizePush(forge, payload, repository) };
    case 'pull_request':
    case 'pull_request_review': {
      const pr: Json = payload.pull_request ?? {};
      return {
        ...base,
        pullRequest: {
          number: Number(pr.number ?? payload.number ?? 0),
          title: String(pr.title ?? ''),
          body: typeof pr.body === 'string' ? pr.body : undefined,
          state: pr.state,
          merged: Boolean(pr.merged) || pr.merged_at != null,
          htmlUrl: pr.html_url,
          additions: numOrUndefined(pr.additions),
          deletions: numOrUndefined(pr.deletions),
          changedFiles: numOrUndefined(pr.changed_files),
          baseBranch: pr.base?.ref,
          headBranch: pr.head?.ref,
        },
      };
    }
    case 'issues':
    case 'issue_comment': {
      const issue: Json = payload.issue ?? {};
      return {
        ...base,
        issue: {
          number: Number(issue.number ?? payload.number ?? 0),
          title: String(issue.title ?? ''),
          body: typeof issue.body === 'string' ? issue.body : undefined,
          state: issue.state,
          htmlUrl: issue.html_url,
          labels: Array.isArray(issue.labels)
            ? issue.labels.map((l: Json | string) => (typeof l === 'string' ? l : String(l?.name ?? ''))).filter(Boolean)
            : [],
        },
      };
    }
    case 'release': {
      const release: Json = payload.release ?? {};
      return {
        ...base,
        release: {
          tagName: String(release.tag_name ?? ''),
          name: release.name ?? undefined,
          body: typeof release.body === 'string' ? release.body : undefined,
          htmlUrl: release.html_url,
          draft: Boolean(release.draft),
          prerelease: Boolean(release.prerelease),
          assetCount: Array.isArray(release.assets) ? release.assets.length : 0,
        },
      };
    }
    case 'fork': {
      const forkee: Json = payload.forkee ?? {};
      return { ...base, forkee: { fullName: String(forkee.full_name ?? ''), htmlUrl: forkee.html_url } };
    }
    case 'create':
    case 'delete':
      return {
        ...base,
        ref: {
          type: payload.ref_type,
          name: payload.ref,
          defaultBranch: payload.master_branch ?? repository.defaultBranch,
        },
      };
    default:
      return base;
  }
}

/** Map forge-specific header event names onto the canonical set. */
export function canonicalEventName(forge: ForgeKind, rawEvent: string): ForgeWebhookEventName {
  switch (rawEvent) {
    case 'push':
    case 'pull_request':
    case 'issues':
    case 'issue_comment':
    case 'release':
    case 'fork':
    case 'create':
    case 'delete':
    case 'repository':
    case 'ping':
      return rawEvent;
    case 'star':
      return 'star';
    case 'watch':
      return 'watch';
    case 'pull_request_review':
    case 'pull_request_review_comment':
      return 'pull_request_review';
    default:
      break;
  }
  if (forge === RIT_FORGE) {
    // the engine's HookEventType.Event() collapses review hooks to these names.
    if (
      rawEvent === 'pull_request_approved' ||
      rawEvent === 'pull_request_rejected' ||
      rawEvent === 'pull_request_comment'
    ) {
      return 'pull_request_review';
    }
    if (rawEvent.startsWith('pull_request')) return 'pull_request';
    if (rawEvent.startsWith('issue')) return 'issues';
  }
  return 'unknown';
}

function normalizeRepository(forge: ForgeKind, repo: Json): ForgeWebhookRepository {
  const fullName: string = repo.full_name ?? '';
  const [ownerFromName, nameFromName] = fullName.split('/');
  return {
    id: repo.id != null ? String(repo.id) : undefined,
    owner: repo.owner?.login ?? repo.owner?.username ?? ownerFromName ?? '',
    name: repo.name ?? nameFromName ?? '',
    fullName,
    htmlUrl: repo.html_url ?? '',
    // GitHub: stargazers_count; the engine: stars_count
    stars: numOrUndefined(forge === RIT_FORGE ? repo.stars_count ?? repo.stargazers_count : repo.stargazers_count ?? repo.stars_count),
    forks: numOrUndefined(repo.forks_count),
    defaultBranch: repo.default_branch ?? repo.master_branch,
    isPrivate: Boolean(repo.private),
  };
}

function normalizePush(forge: ForgeKind, payload: Json, repository: ForgeWebhookRepository) {
  const commits: Json[] = Array.isArray(payload.commits) ? payload.commits : [];
  const ref: string = payload.ref ?? '';
  return {
    ref,
    branch: ref.replace('refs/heads/', '') || 'unknown',
    before: payload.before,
    after: payload.after,
    // GitHub: compare; the engine: compare_url
    compareUrl: payload.compare ?? payload.compare_url,
    forced: Boolean(payload.forced),
    commits: commits.map((c): ForgeWebhookCommit => ({
      sha: String(c.id ?? c.sha ?? ''),
      message: String(c.message ?? ''),
      author: c.author?.username ?? c.author?.name,
      url: c.url ?? (repository.htmlUrl && c.id ? `${repository.htmlUrl}/commit/${c.id}` : undefined),
      timestamp: c.timestamp,
    })),
    totalCommits: numOrUndefined(payload.total_commits) ?? commits.length,
  };
}

function numOrUndefined(value: unknown): number | undefined {
  if (value === null || value === undefined) return undefined;
  const n = Number(value);
  return Number.isNaN(n) ? undefined : n;
}

/**
 * Bridge back to the GitHub payload shape the pre-existing activity extractor
 * and auto-post pipeline (webhookProcessor.ts) consume. For GitHub deliveries
 * callers pass the raw payload through untouched; this is only used for the engine.
 */
export function toGitHubCompatPayload(event: ForgeWebhookEvent): Json {
  const repository = {
    id: event.repository.id,
    full_name: event.repository.fullName,
    name: event.repository.name,
    html_url: event.repository.htmlUrl,
    stargazers_count: event.repository.stars,
    forks_count: event.repository.forks,
    default_branch: event.repository.defaultBranch,
    private: event.repository.isPrivate,
    owner: { login: event.repository.owner },
  };
  const sender = {
    login: event.sender.login,
    avatar_url: event.sender.avatarUrl,
    html_url: event.sender.htmlUrl,
  };
  const out: Json = { action: event.action, sender, repository, forge: event.forge };

  if (event.push) {
    out.ref = event.push.ref;
    out.before = event.push.before;
    out.after = event.push.after;
    out.compare = event.push.compareUrl;
    out.forced = event.push.forced;
    out.commits = event.push.commits.map((c) => ({
      id: c.sha,
      message: c.message,
      url: c.url,
      timestamp: c.timestamp,
      author: { username: c.author, name: c.author },
    }));
  }
  if (event.pullRequest) {
    const pr = event.pullRequest;
    out.number = pr.number;
    out.pull_request = {
      number: pr.number,
      title: pr.title,
      body: pr.body,
      state: pr.state,
      merged: pr.merged,
      html_url: pr.htmlUrl,
      additions: pr.additions,
      deletions: pr.deletions,
      changed_files: pr.changedFiles,
      base: { ref: pr.baseBranch },
      head: { ref: pr.headBranch },
    };
  }
  if (event.issue) {
    out.issue = {
      number: event.issue.number,
      title: event.issue.title,
      body: event.issue.body,
      state: event.issue.state,
      html_url: event.issue.htmlUrl,
      labels: event.issue.labels.map((name) => ({ name })),
    };
  }
  if (event.release) {
    out.release = {
      tag_name: event.release.tagName,
      name: event.release.name,
      body: event.release.body,
      html_url: event.release.htmlUrl,
      draft: event.release.draft,
      prerelease: event.release.prerelease,
      assets: new Array(event.release.assetCount).fill({}),
    };
  }
  if (event.forkee) {
    out.forkee = { full_name: event.forkee.fullName, html_url: event.forkee.htmlUrl };
  }
  if (event.ref) {
    out.ref_type = event.ref.type;
    out.ref = event.ref.name;
    out.master_branch = event.ref.defaultBranch;
  }
  return out;
}
