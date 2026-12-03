// pm2 process definition for Rithub's PR evidence store. Bound to
// 127.0.0.1 only -- public exposure is via Caddy's /evidence* handle block
// on rithub.dev (see /etc/caddy/sites-enabled/rithub-dev.caddy), same
// pattern as /limits*, /code-search*, /export*, /approvals*. No secrets
// file needed: every write forwards the caller's own bearer token for the
// real write-access check (src/rithubClient.mjs) -- this service never
// holds a stored admin credential.
module.exports = {
  apps: [
    {
      name: "rithub-evidence",
      cwd: __dirname,
      script: "bin/start.mjs",
      env: {
        NODE_ENV: "production",
        PORT: "3373",
        RITHUB_BASE_URL: "https://rithub.dev",
        RITHUB_EVIDENCE_DATA_DIR: "/var/lib/rithub-evidence/",
        // Bounds (RIT-OPS: no unbounded growth from a runaway agent loop).
        RITHUB_EVIDENCE_MAX_PER_COMMIT: "50",
        RITHUB_EVIDENCE_MAX_OUTPUT_BYTES: "65536",
        RITHUB_EVIDENCE_MAX_REPO_FILE_BYTES: "10485760",
        RITHUB_EVIDENCE_RATE_LIMIT_PER_MIN: "30",
      },
      autorestart: true,
      max_restarts: 10,
      min_uptime: "10s",
    },
  ],
};
