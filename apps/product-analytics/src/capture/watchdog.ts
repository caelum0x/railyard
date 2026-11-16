// A cheap, in-process watchdog -- no external alerting service. Counts
// consecutive failures of one subsystem (the ingest database pool, or the
// site-directory lookup); past `threshold` in a row it logs loudly once
// (so the failure is impossible to miss in the service's own JSON logs)
// and runs `onTrip` -- for the database pool that recreates it, which is
// the self-heal for the kind of stuck-connection pool that silently
// dropped every analytics batch from 2026-11-15 21:46 UTC to 2026-11-16
// 13:26 UTC. A success streak resets the counter; a cooldown after a trip
// stops a sustained outage from thrashing the pool or flooding the logs.

import type { Logger } from "../log.ts";

export interface WatchdogOptions {
  name: string;
  log: Logger;
  threshold?: number;
  cooldownMs?: number;
  onTrip?: () => void | Promise<void>;
  now?: () => number;
}

export class Watchdog {
  name: string;
  log: Logger;
  threshold: number;
  cooldownMs: number;
  onTrip: () => void | Promise<void>;
  now: () => number;
  streak = 0;
  lastTripAt = 0;

  constructor(opts: WatchdogOptions) {
    this.name = opts.name;
    this.log = opts.log;
    this.threshold = opts.threshold ?? 5;
    this.cooldownMs = opts.cooldownMs ?? 60_000;
    this.onTrip = opts.onTrip ?? (() => undefined);
    this.now = opts.now ?? Date.now;
  }

  /** Call after a success: clears the streak so an isolated blip never trips the watchdog. */
  ok(): void {
    this.streak = 0;
  }

  /** Call after a failure. Trips (loudly, once per cooldown window) once the streak reaches the threshold. */
  fail(err: unknown): void {
    this.streak += 1;
    if (this.streak < this.threshold) return;
    const t = this.now();
    if (t - this.lastTripAt < this.cooldownMs) return;
    this.lastTripAt = t;
    const message = err instanceof Error ? err.message : String(err);
    this.log.error(`${this.name} watchdog tripped: ${this.streak} consecutive failures, recovering`, { streak: this.streak, error: message });
    void this.onTrip();
  }
}
