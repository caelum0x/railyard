import { ForgeKind } from '../types';

/**
 * Canonical webhook event names. GitHub and the engine both use these exact strings
 * for the events we care about; the engine's own review events are folded into
 * `pull_request_review`.
 */
export type ForgeWebhookEventName =
  | 'push'
  | 'pull_request'
  | 'pull_request_review'
  | 'issues'
  | 'issue_comment'
  | 'release'
  | 'star'
  | 'watch'
  | 'fork'
  | 'create'
  | 'delete'
  | 'repository'
  | 'ping'
  | 'unknown';

export interface ForgeWebhookActor {
  login: string;
  avatarUrl: string | undefined;
  htmlUrl: string | undefined;
}

export interface ForgeWebhookRepository {
  id: string | undefined;
  owner: string;
  name: string;
  fullName: string;
  htmlUrl: string;
  stars: number | undefined;
  forks: number | undefined;
  defaultBranch: string | undefined;
  isPrivate: boolean;
}

export interface ForgeWebhookCommit {
  sha: string;
  message: string;
  author: string | undefined;
  url: string | undefined;
  timestamp: string | undefined;
}

export interface ForgeWebhookPush {
  ref: string;
  branch: string;
  before: string | undefined;
  after: string | undefined;
  compareUrl: string | undefined;
  forced: boolean;
  commits: ForgeWebhookCommit[];
  totalCommits: number;
}

export interface ForgeWebhookPullRequest {
  number: number;
  title: string;
  body: string | undefined;
  state: string | undefined;
  merged: boolean;
  htmlUrl: string | undefined;
  additions: number | undefined;
  deletions: number | undefined;
  changedFiles: number | undefined;
  baseBranch: string | undefined;
  headBranch: string | undefined;
}

export interface ForgeWebhookIssue {
  number: number;
  title: string;
  body: string | undefined;
  state: string | undefined;
  htmlUrl: string | undefined;
  labels: string[];
}

export interface ForgeWebhookRelease {
  tagName: string;
  name: string | undefined;
  body: string | undefined;
  htmlUrl: string | undefined;
  draft: boolean;
  prerelease: boolean;
  assetCount: number;
}

/**
 * One internal event, regardless of which forge delivered it. Everything
 * downstream (activity log, auto-post pipeline, notifications) consumes this.
 */
export interface ForgeWebhookEvent {
  forge: ForgeKind;
  /** Canonical event name. */
  event: ForgeWebhookEventName;
  /** Event name exactly as the forge sent it (GitHub's X-GitHub-Event, or Rithub's own forge header — see RIT_FORGE_HEADER_PREFIX). */
  rawEvent: string;
  /** Rithub's forge's finer-grained "...-Event-Type" header when present (e.g. pull_request_sync). */
  rawEventType: string | undefined;
  /** Delivery UUID from the forge, globally unique per forge. */
  deliveryId: string;
  /** Idempotency key used for RepositoryActivity.eventId. GitHub keeps the raw id. */
  eventId: string;
  action: string | undefined;
  sender: ForgeWebhookActor;
  repository: ForgeWebhookRepository;
  push?: ForgeWebhookPush;
  pullRequest?: ForgeWebhookPullRequest;
  issue?: ForgeWebhookIssue;
  release?: ForgeWebhookRelease;
  forkee?: { fullName: string; htmlUrl: string | undefined };
  ref?: { type: string | undefined; name: string | undefined; defaultBranch: string | undefined };
  receivedAt: Date;
  /** Untouched payload for anything not modelled above. */
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  raw: Record<string, any>;
}

/** What the transport layer extracts from headers before any body parsing. */
export interface ForgeWebhookEnvelope {
  forge: ForgeKind;
  event: string;
  eventType: string | undefined;
  deliveryId: string;
  /** Hex HMAC-SHA256 digest with any "sha256=" prefix already stripped. */
  signatureHex: string;
  signatureHeader: string;
}
