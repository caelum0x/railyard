// A plain in-memory sliding-window counter -- "rate-limit writes" from the
// task scope. Single pm2 instance (no clustering here, matching every
// sibling rithub-* service), so in-memory is enough; a restart just resets
// everyone's window, which is the safe direction to fail in (never stuck
// rate-limited forever).
const WINDOW_MS = 60_000;
const windows = new Map(); // key -> number[] (timestamps within the window)

function prune(timestamps, now) {
  while (timestamps.length && now - timestamps[0] > WINDOW_MS) timestamps.shift();
}

/** Returns `true` and records a hit if `key` is still under `limit`
 * requests in the last 60s; returns `false` (no hit recorded) once over. */
export function allow(key, limit) {
  const now = Date.now();
  let timestamps = windows.get(key);
  if (!timestamps) {
    timestamps = [];
    windows.set(key, timestamps);
  }
  prune(timestamps, now);
  if (timestamps.length >= limit) return false;
  timestamps.push(now);
  return true;
}

// Occasional sweep so a long-idle key's array doesn't sit around forever.
setInterval(() => {
  const now = Date.now();
  for (const [key, timestamps] of windows) {
    prune(timestamps, now);
    if (timestamps.length === 0) windows.delete(key);
  }
}, 5 * 60_000).unref?.();
