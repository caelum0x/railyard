// pm2 process definition for Rithub's push-usage/limits page. Bound to
// 127.0.0.1 only -- public exposure is via Caddy's /limits* handle block
// on rithub.dev (see /etc/caddy/sites-enabled/rithub-dev.caddy), same
// pattern already used for /protect*/billing*/export*/device*.
module.exports = {
  apps: [
    {
      name: "rithub-limits",
      cwd: __dirname,
      script: "bin/start.mjs",
      env: {
        NODE_ENV: "production",
        PORT: "3369",
        RITHUB_BASE_URL: "https://rithub.dev",
        RITHUB_DB_CONTAINER: "rithub-server-postgres",
        RITHUB_PRO_USERS_FILE: "/var/lib/rithub-lifecycle/pro-users.json",
        RITHUB_DAILY_COMMIT_CAP: "2000",
        RITHUB_DAILY_PUSH_CAP_PER_REPO: "500",
      },
      autorestart: true,
      max_restarts: 10,
      min_uptime: "10s",
    },
  ],
};
