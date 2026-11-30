// Best-effort lookup of a login's own GitHub OAuth token, for the small
// slice of real users who signed up through "Continue with GitHub" while
// that sign-in path was still enabled (disabled site-wide 2026-11-27,
// see /etc/caddy/sites-enabled/rithub-dev.caddy's redir comment -- the
// owner's GitHub account the OAuth app was registered under is flagged).
// Exact same query rithub-agent.sh already runs in production.
//
// This is a convenience, never the only path: most users today have no
// row here (GitHub sign-in is off), so the /protect page always also
// accepts a pasted token. Fails closed (returns null) on any error --
// never blocks the request.

import { execFile } from "node:child_process";

const GITEA_DB_CONTAINER = process.env.GITEA_DB_CONTAINER || "railyard-gitea-gitea-postgres-1";

function runDockerPsql(sql) {
  return new Promise((resolve) => {
    execFile(
      "docker",
      ["exec", "-i", GITEA_DB_CONTAINER, "psql", "-U", "gitea", "-d", "gitea", "-t", "-A", "-c", sql],
      { timeout: 5000 },
      (err, stdout) => {
        if (err) {
          resolve(null);
          return;
        }
        const value = stdout.trim();
        resolve(value || null);
      },
    );
  });
}

/** @param {string} login Rithub username (case-sensitive, matches the row as stored). */
export async function lookupStoredGithubToken(login) {
  const safe = login.replace(/'/g, "''");
  const sql = `SELECT elu.access_token FROM external_login_user elu JOIN "user" u ON u.id = elu.user_id JOIN login_source ls ON ls.id = elu.login_source_id WHERE ls.name = 'GitHub' AND u.name = '${safe}' AND elu.access_token IS NOT NULL AND elu.access_token != '' LIMIT 1;`;
  return runDockerPsql(sql);
}
