// pm2 process definition for Rithub's agent push-approval service
// (RIT-ACT, 2026-12-01). Bound to 127.0.0.1 only -- public exposure is via
// Caddy's /approvals* handle block on rithub.dev (see
// /etc/caddy/sites-enabled/rithub-dev.caddy), same pattern already used
// for /protect*, /billing*, /device*. No secrets file needed: unlike
// rithub-outage-protect/rithub-billing, this service never holds a stored
// admin credential -- every request brings its own token (see
// src/gitOps.mjs's header comment for why that is the point).
module.exports = {
  apps: [
    {
      name: "rithub-approvals",
      cwd: __dirname,
      script: "bin/start.mjs",
      env: {
        NODE_ENV: "production",
        PORT: "3361",
        RITHUB_BASE_URL: "https://rithub.dev",
        RITHUB_APPROVALS_DATA_DIR: "/var/lib/rithub-approvals/",
      },
      autorestart: true,
      max_restarts: 10,
      min_uptime: "10s",
    },
  ],
};
