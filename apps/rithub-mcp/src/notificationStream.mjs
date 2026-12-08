// RIT-14: a real-time, agent-subscribable notification stream, as the
// companion to the poll-based list_notifications/mark_read MCP tools in
// tools.mjs. Those two tools proxy the engine's own per-user notification
// inbox (GET/PUT/PATCH /notifications*); this module is the push half --
// a repo (or org) webhook, registered once on the engine, lands here and
// is re-broadcast over Server-Sent Events to every agent subscribed to
// that repo, normalized and timestamped so an agent never has to parse
// the engine's raw webhook payload shape itself.
//
// Same "thin, dependency-free, real receiver" shape as
// apps/rithub-server/integrations/railyard/webhook-bridge/bridge.mjs (the
// billing bridge) -- this module intentionally does NOT touch that file:
// billing and agent-notification delivery are different concerns with
// different failure modes (a dropped billing event loses money; a dropped
// notification event is just missed by an agent that can still poll
// list_notifications to catch up), so they stay two independent listeners
// even though both sit behind the same kind of webhook delivery.
import crypto from "node:crypto";
import { FORGE_HEADER_PREFIX_LOWER, FORK_HEADER_PREFIX_LOWER } from "./forgeId.mjs";

export const SIGNATURE_HEADER = `${FORGE_HEADER_PREFIX_LOWER}signature`;
export const FORK_SIGNATURE_HEADER = `${FORK_HEADER_PREFIX_LOWER}signature`;
export const EVENT_HEADER = `${FORGE_HEADER_PREFIX_LOWER}event`;
export const FORK_EVENT_HEADER = `${FORK_HEADER_PREFIX_LOWER}event`;
export const DELIVERY_HEADER = `${FORGE_HEADER_PREFIX_LOWER}delivery`;
export const FORK_DELIVERY_HEADER = `${FORK_HEADER_PREFIX_LOWER}delivery`;

/** Constant-time compare (same primitive as the billing bridge's safeEqual). */
function safeEqual(a, b) {
  const ba = Buffer.from(String(a));
  const bb = Buffer.from(String(b));
  return ba.length === bb.length && crypto.timingSafeEqual(ba, bb);
}

/** Verifies the webhook sender's own HMAC-SHA256-over-raw-body-hex signature. No secret configured -> reject (fail closed; unlike the billing bridge's forge route, this one carries no funds risk either way, but an unsigned deliverer is also an unauthenticated one -- nothing good comes from accepting it silently). */
export function verifySignature(rawBody, headerSig, secret) {
  if (!secret) return false;
  if (!headerSig) return false;
  const mac = crypto.createHmac("sha256", secret).update(rawBody).digest("hex");
  return safeEqual(mac, headerSig);
}

/**
 * Resolves the secret to verify ONE repo's webhook delivery against.
 * Multi-tenant safe by the same design the billing bridge was fixed to
 * use on 2026-11-09: RITHUB_EVENTS_WEBHOOK_SECRET_MAP, keyed by
 * "owner/repo", lets each repo verify only against its own secret, so a
 * secret one repo owner configured can never authenticate a payload
 * claiming to be a different repo. A repo absent from the map returns
 * undefined, which the caller must treat as a hard reject.
 * RITHUB_EVENTS_WEBHOOK_SECRET alone (no map) is the single-tenant/dev
 * fallback, matching the same pattern.
 */
export function resolveEventsSecret(repoFullName, env = process.env) {
  const rawMap = env.RITHUB_EVENTS_WEBHOOK_SECRET_MAP;
  if (rawMap) {
    let map;
    try {
      map = JSON.parse(rawMap);
    } catch {
      return undefined;
    }
    const id = String(repoFullName || "");
    if (map && typeof map === "object" && Object.prototype.hasOwnProperty.call(map, id)) return String(map[id]);
    return undefined;
  }
  return env.RITHUB_EVENTS_WEBHOOK_SECRET || "";
}

function actorOf(payload) {
  return payload?.sender?.login || payload?.sender?.username || payload?.pusher?.login || null;
}

function mentionsIn(text) {
  if (!text) return [];
  const out = new Set();
  for (const m of String(text).matchAll(/@([a-zA-Z0-9][a-zA-Z0-9-]{0,38})/g)) out.add(m[1]);
  return [...out];
}

/**
 * Normalizes one webhook delivery into the shape agents receive over
 * /events. Returns null for an event type this stream doesn't carry
 * (the delivery is still a no-op 200, not an error -- an agent/org can
 * subscribe its repo to every event type the engine offers without this
 * stream choking on the ones it doesn't map).
 */
export function classifyEvent(eventType, payload, { deliveryId, receivedAt } = {}) {
  const repo = payload?.repository?.full_name || null;
  const base = {
    id: deliveryId || crypto.randomUUID(),
    event: eventType,
    action: payload?.action || null,
    repo,
    actor: actorOf(payload),
    received_at: receivedAt || new Date().toISOString(),
  };

  switch (eventType) {
    case "pull_request":
    case "pull_request_sync": {
      const pr = payload?.pull_request;
      if (!pr) return null;
      const kind = payload?.action === "opened" ? "pull_request_opened" : payload?.action === "review_requested" ? "review_requested" : payload?.action === "closed" && pr.merged ? "pull_request_merged" : "pull_request_updated";
      return { ...base, kind, number: pr.number, title: pr.title, html_url: pr.html_url, requested_reviewer: payload?.requested_reviewer?.login || null };
    }
    case "pull_request_review_request": {
      const pr = payload?.pull_request;
      return { ...base, kind: "review_requested", number: pr?.number ?? null, title: pr?.title ?? null, html_url: pr?.html_url ?? null, requested_reviewer: payload?.requested_reviewer?.login || null };
    }
    case "pull_request_review": {
      const pr = payload?.pull_request;
      const review = payload?.review;
      return { ...base, kind: "pull_request_review", number: pr?.number ?? null, title: pr?.title ?? null, html_url: pr?.html_url ?? review?.html_url ?? null, state: review?.state ?? null };
    }
    case "issue_comment":
    case "pull_request_review_comment": {
      const target = payload?.issue || payload?.pull_request;
      const comment = payload?.comment;
      if (!comment) return null;
      return { ...base, kind: "comment", number: target?.number ?? null, title: target?.title ?? null, html_url: comment.html_url || target?.html_url || null, body: typeof comment.body === "string" ? comment.body.slice(0, 2000) : "", mentions: mentionsIn(comment.body) };
    }
    case "issues": {
      const issue = payload?.issue;
      if (!issue) return null;
      return { ...base, kind: payload?.action === "opened" ? "issue_opened" : "issue_updated", number: issue.number, title: issue.title, html_url: issue.html_url };
    }
    case "status": {
      return { ...base, kind: "ci_result", state: payload?.state ?? null, context: payload?.context ?? null, description: payload?.description ?? null, target_url: payload?.target_url ?? null, sha: payload?.sha ?? null };
    }
    case "workflow_run": {
      const run = payload?.workflow_run;
      if (!run) return null;
      return { ...base, kind: "ci_result", state: run.conclusion || run.status || null, context: run.name ?? null, html_url: run.html_url ?? null, sha: run.head_sha ?? null };
    }
    case "workflow_job": {
      const job = payload?.workflow_job;
      if (!job) return null;
      return { ...base, kind: "ci_result", state: job.conclusion || job.status || null, context: job.name ?? null, html_url: job.html_url ?? null, sha: job.head_sha ?? null };
    }
    default:
      return null;
  }
}

/** Reads the webhook headers off an IncomingMessage-like `req.headers`, accepting either the engine's native header prefix or the soft-fork's. */
export function readWebhookHeaders(headers) {
  const get = (name) => {
    const v = headers[name];
    return Array.isArray(v) ? v[0] : v;
  };
  const eventType = get(EVENT_HEADER) || get(FORK_EVENT_HEADER) || "";
  const deliveryId = get(DELIVERY_HEADER) || get(FORK_DELIVERY_HEADER) || "";
  const signature = get(SIGNATURE_HEADER) || get(FORK_SIGNATURE_HEADER) || "";
  return { eventType: String(eventType), deliveryId: String(deliveryId), signature: String(signature) };
}

const DEFAULT_BACKLOG = 200;

/**
 * In-memory pub/sub for /events. One hub per process (http.mjs holds a
 * single instance); scoped per repo full_name so one subscriber can never
 * see another repo's events even if they share this process. A small
 * ring buffer per repo lets a client resuming with `Last-Event-ID` (or a
 * fresh GET right after connecting) still get the last few events it
 * might otherwise race -- this is a live stream, not a durable queue, so
 * a long-disconnected subscriber should fall back to list_notifications
 * to catch up, not rely on an unbounded backlog here.
 */
export function createHub({ backlogSize = DEFAULT_BACKLOG } = {}) {
  /** @type {Map<string, Set<{res: import('node:http').ServerResponse, lastSentId: string}>>} */
  const subscribers = new Map();
  /** @type {Map<string, Array<object>>} */
  const backlog = new Map();

  function backlogFor(repo) {
    let list = backlog.get(repo);
    if (!list) {
      list = [];
      backlog.set(repo, list);
    }
    return list;
  }

  function publish(repo, event) {
    const list = backlogFor(repo);
    list.push(event);
    if (list.length > backlogSize) list.splice(0, list.length - backlogSize);
    const subs = subscribers.get(repo);
    if (!subs) return 0;
    const line = `id: ${event.id}\nevent: ${event.kind}\ndata: ${JSON.stringify(event)}\n\n`;
    let sent = 0;
    for (const sub of subs) {
      try {
        sub.res.write(line);
        sent++;
      } catch {
        // dead connection; its own 'close' handler (registered by the
        // caller) removes it from `subs` -- nothing to do here.
      }
    }
    return sent;
  }

  function subscribe(repo, res, { lastEventId } = {}) {
    let subs = subscribers.get(repo);
    if (!subs) {
      subs = new Set();
      subscribers.set(repo, subs);
    }
    const entry = { res };
    subs.add(entry);
    if (lastEventId) {
      const list = backlogFor(repo);
      const idx = list.findIndex((e) => e.id === lastEventId);
      const replay = idx >= 0 ? list.slice(idx + 1) : [];
      for (const event of replay) {
        try {
          res.write(`id: ${event.id}\nevent: ${event.kind}\ndata: ${JSON.stringify(event)}\n\n`);
        } catch {
          break;
        }
      }
    }
    return () => {
      subs.delete(entry);
      if (subs.size === 0) subscribers.delete(repo);
    };
  }

  function recent(repo, limit = 50) {
    return backlogFor(repo).slice(-limit);
  }

  function subscriberCount(repo) {
    return subscribers.get(repo)?.size ?? 0;
  }

  return { publish, subscribe, recent, subscriberCount };
}
