import { test } from "node:test";
import assert from "node:assert/strict";
import crypto from "node:crypto";

import { verifySignature, resolveEventsSecret, classifyEvent, readWebhookHeaders, createHub, SIGNATURE_HEADER, EVENT_HEADER, DELIVERY_HEADER } from "../src/notificationStream.mjs";

function sign(body, secret) {
  return crypto.createHmac("sha256", secret).update(body).digest("hex");
}

test("verifySignature accepts a correct HMAC and rejects a wrong secret, missing header, or empty secret", () => {
  const body = JSON.stringify({ a: 1 });
  const good = sign(body, "s3cret");
  assert.equal(verifySignature(body, good, "s3cret"), true);
  assert.equal(verifySignature(body, good, "wrong"), false);
  assert.equal(verifySignature(body, undefined, "s3cret"), false);
  assert.equal(verifySignature(body, good, ""), false);
  assert.equal(verifySignature(body, good, undefined), false);
});

test("resolveEventsSecret: single-tenant fallback with no map", () => {
  assert.equal(resolveEventsSecret("alice/demo", { RITHUB_EVENTS_WEBHOOK_SECRET: "global" }), "global");
  assert.equal(resolveEventsSecret("alice/demo", {}), "");
});

test("resolveEventsSecret: per-repo map, fails closed for a repo not in the map", () => {
  const env = { RITHUB_EVENTS_WEBHOOK_SECRET_MAP: JSON.stringify({ "alice/demo": "alice-secret" }) };
  assert.equal(resolveEventsSecret("alice/demo", env), "alice-secret");
  assert.equal(resolveEventsSecret("bob/other", env), undefined);
});

test("resolveEventsSecret: a secret known to one repo can never verify a payload claiming to be a different repo", () => {
  const env = { RITHUB_EVENTS_WEBHOOK_SECRET_MAP: JSON.stringify({ "alice/demo": "alice-secret" }) };
  const forgedBody = JSON.stringify({ repository: { full_name: "bob/other" } });
  const sigMadeWithAlicesSecret = sign(forgedBody, "alice-secret");
  const secretForClaimedRepo = resolveEventsSecret("bob/other", env);
  assert.equal(secretForClaimedRepo, undefined);
  // Even if a caller tried anyway, there is no secret to verify against.
  assert.equal(verifySignature(forgedBody, sigMadeWithAlicesSecret, secretForClaimedRepo || ""), false);
});

test("classifyEvent: pull_request opened -> pull_request_opened with number/title/url", () => {
  const payload = { action: "opened", repository: { full_name: "alice/demo" }, pull_request: { number: 7, title: "Fix thing", html_url: "https://rithub.dev/alice/demo/pulls/7" }, sender: { login: "bob" } };
  const event = classifyEvent("pull_request", payload, { deliveryId: "d1", receivedAt: "2026-12-08T00:00:00.000Z" });
  assert.equal(event.kind, "pull_request_opened");
  assert.equal(event.id, "d1");
  assert.equal(event.repo, "alice/demo");
  assert.equal(event.number, 7);
  assert.equal(event.actor, "bob");
  assert.equal(event.received_at, "2026-12-08T00:00:00.000Z");
});

test("classifyEvent: pull_request review_requested -> review_requested", () => {
  const payload = { action: "review_requested", repository: { full_name: "alice/demo" }, pull_request: { number: 3, title: "T", html_url: "u" }, requested_reviewer: { login: "carol" } };
  const event = classifyEvent("pull_request", payload, {});
  assert.equal(event.kind, "review_requested");
  assert.equal(event.requested_reviewer, "carol");
});

test("classifyEvent: issue_comment carries mentions parsed from the comment body", () => {
  const payload = { repository: { full_name: "alice/demo" }, issue: { number: 2, title: "Bug", html_url: "u" }, comment: { body: "hey @carol can you take a look, cc @dave", html_url: "c" } };
  const event = classifyEvent("issue_comment", payload, {});
  assert.equal(event.kind, "comment");
  assert.deepEqual(event.mentions, ["carol", "dave"]);
});

test("classifyEvent: status event -> ci_result", () => {
  const payload = { repository: { full_name: "alice/demo" }, state: "success", context: "ci/build", sha: "abc123" };
  const event = classifyEvent("status", payload, {});
  assert.equal(event.kind, "ci_result");
  assert.equal(event.state, "success");
});

test("classifyEvent: workflow_run conclusion -> ci_result", () => {
  const payload = { repository: { full_name: "alice/demo" }, workflow_run: { conclusion: "failure", name: "CI", html_url: "u", head_sha: "sha1" } };
  const event = classifyEvent("workflow_run", payload, {});
  assert.equal(event.kind, "ci_result");
  assert.equal(event.state, "failure");
});

test("classifyEvent: unmapped event type returns null (not an error)", () => {
  assert.equal(classifyEvent("fork", { repository: { full_name: "alice/demo" } }, {}), null);
});

test("readWebhookHeaders reads the engine's native header prefix", () => {
  const headers = { [SIGNATURE_HEADER]: "sig", [EVENT_HEADER]: "pull_request", [DELIVERY_HEADER]: "d-1" };
  const out = readWebhookHeaders(headers);
  assert.equal(out.eventType, "pull_request");
  assert.equal(out.deliveryId, "d-1");
  assert.equal(out.signature, "sig");
});

test("readWebhookHeaders falls back to the soft-fork's header prefix", () => {
  const out = readWebhookHeaders({ "x-forgejo-signature": "sig2", "x-forgejo-event": "issues", "x-forgejo-delivery": "d-2" });
  assert.equal(out.eventType, "issues");
  assert.equal(out.deliveryId, "d-2");
  assert.equal(out.signature, "sig2");
});

test("hub: publish fans out to every subscriber of that repo only, in order, with the event's own id", () => {
  const hub = createHub();
  const seenA = [];
  const seenB = [];
  const fakeRes = (sink) => ({ write: (line) => sink.push(line) });
  hub.subscribe("alice/demo", fakeRes(seenA));
  hub.subscribe("bob/other", fakeRes(seenB));
  hub.publish("alice/demo", { id: "1", kind: "pull_request_opened" });
  assert.equal(seenA.length, 1);
  assert.ok(seenA[0].includes("id: 1"));
  assert.equal(seenB.length, 0);
});

test("hub: a new subscriber with Last-Event-ID replays only events after that id", () => {
  const hub = createHub();
  hub.publish("alice/demo", { id: "1", kind: "k" });
  hub.publish("alice/demo", { id: "2", kind: "k" });
  hub.publish("alice/demo", { id: "3", kind: "k" });
  const seen = [];
  hub.subscribe("alice/demo", { write: (line) => seen.push(line) }, { lastEventId: "1" });
  assert.equal(seen.length, 2);
  assert.ok(seen[0].includes("id: 2"));
  assert.ok(seen[1].includes("id: 3"));
});

test("hub: unsubscribe stops further delivery to that subscriber", () => {
  const hub = createHub();
  const seen = [];
  const unsubscribe = hub.subscribe("alice/demo", { write: (line) => seen.push(line) });
  hub.publish("alice/demo", { id: "1", kind: "k" });
  unsubscribe();
  hub.publish("alice/demo", { id: "2", kind: "k" });
  assert.equal(seen.length, 1);
  assert.equal(hub.subscriberCount("alice/demo"), 0);
});

test("hub: recent() returns the ring buffer capped at backlogSize", () => {
  const hub = createHub({ backlogSize: 3 });
  for (let i = 1; i <= 5; i++) hub.publish("alice/demo", { id: String(i), kind: "k" });
  const recent = hub.recent("alice/demo", 10);
  assert.deepEqual(recent.map((e) => e.id), ["3", "4", "5"]);
});
