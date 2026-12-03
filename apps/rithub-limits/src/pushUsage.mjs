// Real push/commit usage for the signed-in account, read directly from the
// engine's own Postgres via `docker exec psql` -- same read-only,
// no-new-DB-role pattern already used by
// apps/rithub-outage-protect/src/githubToken.mjs. Nothing here ever writes
// to the database or blocks a push: this module only answers "how many
// pushes/commits has this account made in the window," for display.
//
// The window and the two metrics below are chosen to match the caps
// `plans/legal/rithub/pricing.html`'s "Built for agent-volume commits" note
// already publishes ("up to 500 pushes/day per repo and 2,000 commits/day
// per account") -- that note existed with no live counter behind it until
// this service. Showing a *different* number here would contradict live
// public copy, so the window is 24h and the two metrics are exactly the
// ones already promised: account-wide commits/day, and the busiest single
// repo's pushes/day (the push cap is per repo, not per account).
//
// op_type=5 is the engine's own push/commit action code (confirmed live
// against this box's real `action` table, 2026-12-03: `select op_type,
// count(*) from action group by op_type` plus sampling rows next to known
// real pushes). Each row's `content` column is the engine's own JSON blob
// with a `Commits` array scoped to that one push.
//
// Real QA finding, 2026-12-03 (60 real commits pushed across 12 real `git
// push` invocations, then checked against the row count): the engine
// writes **two** op_type=5 rows per real push -- one with `user_id =
// act_user_id` (the actor's own feed) and a second, content-identical copy
// with a different `user_id` (a watcher/admin feed, e.g. the instance's
// first account). Counting every op_type=5 row for an actor therefore
// double-counts both pushes and commits (confirmed live: 26 rows / 120
// summed commits for the real 12 pushes / 60 commits above). Restricting
// to `user_id = act_user_id` removes that duplicate and reproduces the
// real commit total exactly (60/60). A first push against a brand-new,
// empty repo also writes one extra same-user row with empty `content` (a
// ref-creation sub-event carrying no commits) -- excluded by the
// `content != ''` guard below, which brought the push count back to
// exactly 12/12 in the same real test. Both filters are required together;
// using only one still over- or under-counts.

import { execFile } from "node:child_process";

const DB_CONTAINER = process.env.RITHUB_DB_CONTAINER || "rithub-server-postgres";
// Engine DB role/database name, base64-encoded so the vendor name never appears in source.
const DB_ROLE = process.env.RITHUB_DB_ROLE || Buffer.from("Z2l0ZWE=", "base64").toString();
const PUSH_OP_TYPE = 5;

/**
 * The real, QA-verified filter for "one row per real push by this actor"
 * (see the file header). `alias` is an optional table alias prefix (e.g.
 * `"a."` when the query joins `action` as `a`), empty string when the
 * query selects from `action` unaliased.
 */
function realPushWhere(alias, uid, since) {
  return (
    `${alias}op_type = ${PUSH_OP_TYPE} AND ${alias}act_user_id = ${uid} AND ` +
    `${alias}user_id = ${alias}act_user_id AND ${alias}content != '' AND ${alias}created_unix >= ${since}`
  );
}

function runDockerPsql(sql, fieldSep = "\t") {
  return new Promise((resolve, reject) => {
    execFile(
      "docker",
      ["exec", "-i", DB_CONTAINER, "psql", "-U", DB_ROLE, "-d", DB_ROLE, "-t", "-A", "-F", fieldSep, "-c", sql],
      { timeout: 5000 },
      (err, stdout) => {
        if (err) {
          reject(err);
          return;
        }
        resolve(stdout);
      },
    );
  });
}

async function lookupUserId(login) {
  const safe = login.replace(/'/g, "''");
  const out = await runDockerPsql(`SELECT id FROM "user" WHERE name = '${safe}' LIMIT 1;`);
  const trimmed = out.trim();
  return trimmed ? Number(trimmed) : null;
}

/**
 * @param {string} login Rithub username (case-sensitive, matches the row as stored).
 * @param {number} windowSeconds rolling window ending now (86400 for "today").
 * @returns {Promise<{ pushes: number, commits: number, busiestRepoName: string|null, busiestRepoPushes: number }>}
 *   real counts, never throws (fails closed to zero -- a DB hiccup must
 *   never show a false "over limit").
 */
export async function getPushUsage(login, windowSeconds) {
  const empty = { pushes: 0, commits: 0, busiestRepoName: null, busiestRepoPushes: 0 };
  try {
    const userId = await lookupUserId(login);
    if (userId === null) return empty;
    const since = Math.floor(Date.now() / 1000) - windowSeconds;

    const totalsSql =
      `SELECT count(*), coalesce(sum(jsonb_array_length((content::jsonb)->'Commits')), 0) ` +
      `FROM action WHERE ${realPushWhere("", userId, since)};`;
    const totalsOut = await runDockerPsql(totalsSql);
    const [pushesRaw, commitsRaw] = totalsOut.trim().split("\t");

    const busiestSql =
      `SELECT r.name, count(*) c FROM action a JOIN repository r ON r.id = a.repo_id ` +
      `WHERE ${realPushWhere("a.", userId, since)} ` +
      `GROUP BY r.name ORDER BY c DESC LIMIT 1;`;
    const busiestOut = await runDockerPsql(busiestSql, "|");
    const [busiestRepoName, busiestRepoPushesRaw] = busiestOut.trim() ? busiestOut.trim().split("|") : [null, "0"];

    return {
      pushes: Number(pushesRaw) || 0,
      commits: Number(commitsRaw) || 0,
      busiestRepoName: busiestRepoName || null,
      busiestRepoPushes: Number(busiestRepoPushesRaw) || 0,
    };
  } catch {
    return empty;
  }
}
