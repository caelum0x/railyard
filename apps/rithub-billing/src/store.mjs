// Admin-visible entitlement record. Real quota/rate-limit enforcement on
// the engine integration/MCP isn't wired yet (RIT-MON ships checkout + webhook + this record
// honestly, per the lane's own fallback instruction) -- this file is the
// source of truth for "who has paid" until that lands.

import fs from "node:fs";
import path from "node:path";

const DATA_DIR = new URL("../data/", import.meta.url).pathname;
const STATE_FILE = path.join(DATA_DIR, "entitlements.json");
const EVENTS_FILE = path.join(DATA_DIR, "webhook-events.jsonl");

function readState() {
  try {
    const raw = fs.readFileSync(STATE_FILE, "utf8");
    return JSON.parse(raw);
  } catch {
    return { customers: {} };
  }
}

function writeState(state) {
  fs.mkdirSync(DATA_DIR, { recursive: true });
  const tmp = `${STATE_FILE}.tmp-${process.pid}`;
  fs.writeFileSync(tmp, JSON.stringify(state, null, 2));
  fs.renameSync(tmp, STATE_FILE);
}

export function appendRawEvent(webhookId, eventType, body) {
  fs.mkdirSync(DATA_DIR, { recursive: true });
  const line = JSON.stringify({ receivedAt: new Date().toISOString(), webhookId, eventType, body }) + "\n";
  fs.appendFileSync(EVENTS_FILE, line);
}

// Idempotency: has this webhook-id already been applied?
export function alreadyProcessed(webhookId) {
  const state = readState();
  return Boolean(state.processedWebhookIds && state.processedWebhookIds[webhookId]);
}

export function markProcessed(webhookId) {
  const state = readState();
  state.processedWebhookIds = state.processedWebhookIds || {};
  state.processedWebhookIds[webhookId] = new Date().toISOString();
  writeState(state);
}

/**
 * Upsert the entitlement record for one customer, keyed by Dodo customer_id
 * (fallback to email if customer_id is absent on an event).
 */
export function upsertEntitlement({ customerId, email, plan, status, eventType, subscriptionId, raw }) {
  const state = readState();
  const key = customerId || email || "unknown";
  const existing = state.customers[key] || {};
  state.customers[key] = {
    ...existing,
    customerId: customerId ?? existing.customerId ?? null,
    email: email ?? existing.email ?? null,
    plan: plan ?? existing.plan ?? "pro",
    status: status ?? existing.status ?? "unknown",
    subscriptionId: subscriptionId ?? existing.subscriptionId ?? null,
    lastEventType: eventType,
    updatedAt: new Date().toISOString(),
    rithubUsername: existing.rithubUsername ?? null,
  };
  writeState(state);
  return state.customers[key];
}

export function listEntitlements() {
  const state = readState();
  return state.customers || {};
}
