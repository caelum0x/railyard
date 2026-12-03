// Admin-visible fulfillment queue for the one-time migration concierge
// plan ($149). rithub-lifecycle's Pro pass (../rithub-lifecycle/rithub_pro.py)
// opens a task here the first time it sees a granted concierge payment and
// writes `${RITHUB_CONCIERGE_TASKS_FILE}`:
// `{ "<entitlement key>": { email, login, status: "open"|"done", openedAt, doneAt } }`.
// A human closes a task with:
//   rithub-lifecycle.py --fulfill-concierge <key>
// once the repos are actually moved -- there is no auto-close, since moving
// the repos is a real human/agent task, not something a timer can verify.

import fs from "node:fs";

const DEFAULT_CONCIERGE_TASKS_FILE = "/var/lib/rithub-lifecycle/concierge-tasks.json";

function conciergeTasksFile() {
  return process.env.RITHUB_CONCIERGE_TASKS_FILE || DEFAULT_CONCIERGE_TASKS_FILE;
}

function readConciergeTasks(filePath) {
  try {
    const raw = fs.readFileSync(filePath, "utf8");
    const parsed = JSON.parse(raw);
    return parsed && typeof parsed === "object" && !Array.isArray(parsed) ? parsed : {};
  } catch {
    return {};
  }
}

/** Owner-admin view: every concierge task ever opened, open or done. */
export function listConciergeTasks(filePath = conciergeTasksFile()) {
  return readConciergeTasks(filePath);
}

/** Just the ones still waiting on a human -- the actual queue to work. */
export function listOpenConciergeTasks(filePath = conciergeTasksFile()) {
  const tasks = readConciergeTasks(filePath);
  return Object.fromEntries(Object.entries(tasks).filter(([, t]) => (t.status || "open") === "open"));
}
