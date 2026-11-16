// Postgres access. Request paths run inside `asProject`: one transaction as
// the `pa_app` role (row level security on) with `pa.project_id` set, and
// every query also binds project_id. Jobs use `asOwner` and bind project_id
// themselves. Request-path transactions stop at PROJECT_STATEMENT_TIMEOUT_MS
// per statement (the pool is small and shared with capture); code that needs
// longer sets its own `set local statement_timeout`.

import pg from "pg";

export type Client = pg.PoolClient;

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

export function isUuid(v: unknown): v is string {
  return typeof v === "string" && UUID.test(v);
}

/** Default per-statement limit inside asProject. */
export const PROJECT_STATEMENT_TIMEOUT_MS = 60_000;

export interface DbOptions {
  projectTimeoutMs?: number;
}

/**
 * A connection the pool just handed us is validated with a cheap `select 1`
 * before use (test-on-checkout): a connection the server has quietly closed
 * or that is wedged behind a dead TCP session comes back as an error here
 * instead of inside the caller's real transaction, and `release(err)` tells
 * pg-pool to discard it rather than hand the same broken client to the next
 * caller. One retry covers the case where the first slot handed back was
 * bad; a second failure is real and propagates.
 */
async function connectValidated(pool: pg.Pool): Promise<pg.PoolClient> {
  let lastErr: unknown;
  for (let attempt = 0; attempt < 2; attempt++) {
    const c = await pool.connect();
    try {
      await c.query("select 1");
      return c;
    } catch (err) {
      lastErr = err;
      c.release(err as Error);
    }
  }
  throw lastErr;
}

export class Db {
  pool: pg.Pool;
  projectTimeoutMs: number;
  url: string;
  maxConns: number;

  constructor(url: string, max = 5, opts: DbOptions = {}) {
    this.projectTimeoutMs = Math.max(1, Math.floor(opts.projectTimeoutMs ?? PROJECT_STATEMENT_TIMEOUT_MS));
    this.url = url;
    this.maxConns = max;
    this.pool = this.buildPool();
  }

  /**
   * Pool settings that recover on their own, so one stuck connection cannot
   * quietly take the whole pool down the way railyard-directory's PostgREST
   * pool did on 2026-11-15 (one connection idle for 18 days, every later
   * acquire timing out with PGRST003):
   *   - connectionTimeoutMillis: an acquire gives up after 5s instead of
   *     hanging forever, so a caller fails fast and the watchdog above it
   *     can see the failure and act.
   *   - maxLifetimeSeconds: every connection is recycled at least every 30
   *     minutes, so a connection wedged by a long-idle transaction or a
   *     network blip cannot stay in the pool indefinitely.
   *   - idleTimeoutMillis: unused connections beyond min are closed after
   *     30s, same as before.
   */
  buildPool(): pg.Pool {
    const pool = new pg.Pool({
      connectionString: this.url,
      max: this.maxConns,
      idleTimeoutMillis: 30_000,
      connectionTimeoutMillis: 5_000,
      maxLifetimeSeconds: 30 * 60,
      application_name: "product-analytics",
    });
    pool.on("error", (err) => console.error(`product-analytics: idle database client error: ${err.message}`));
    return pool;
  }

  /**
   * Tears down the current pool and opens a fresh one in its place. This is
   * the ingest watchdog's self-heal (`capture/watchdog.ts`): when batches
   * keep failing even with the recovering settings above, replacing the
   * pool outright is the same fix a human restarting the container would
   * apply, done in-process with no deploy and no downtime for new requests
   * (they use the new pool immediately; `old.end()` just lets in-flight
   * work on the old pool drain).
   */
  async recreate(): Promise<void> {
    const old = this.pool;
    this.pool = this.buildPool();
    await old.end().catch((err: unknown) => console.error(`product-analytics: error closing the old pool: ${(err as Error).message}`));
  }

  async tx<T>(fn: (c: Client) => Promise<T>, projectId: string | null): Promise<T> {
    if (projectId !== null && !isUuid(projectId)) throw new Error("project id must be a uuid");
    const c = await connectValidated(this.pool);
    try {
      await c.query("begin");
      if (projectId !== null) {
        await c.query("set local role pa_app");
        await c.query(`set local statement_timeout = ${this.projectTimeoutMs}`);
        await c.query("select set_config('pa.project_id', $1, true)", [projectId]);
      }
      const out = await fn(c);
      await c.query("commit");
      return out;
    } catch (err) {
      await c.query("rollback").catch(() => undefined);
      throw err;
    } finally {
      c.release();
    }
  }

  /** One transaction scoped to one project (RLS on). */
  asProject<T>(projectId: string, fn: (c: Client) => Promise<T>): Promise<T> {
    return this.tx(fn, projectId);
  }

  /** One transaction as the database owner, for jobs. Callers bind project_id. */
  asOwner<T>(fn: (c: Client) => Promise<T>): Promise<T> {
    return this.tx(fn, null);
  }

  async query<R extends pg.QueryResultRow = Record<string, unknown>>(sql: string, params: unknown[] = []): Promise<R[]> {
    const r = await this.pool.query<R>(sql, params);
    return r.rows;
  }

  close(): Promise<void> {
    return this.pool.end();
  }
}
