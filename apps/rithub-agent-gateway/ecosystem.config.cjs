// pm2 process definition for Rithub's agent-push server-side enforcement
// gateway (RIT-ACT gap 1, 2026-12-01). Bound to 127.0.0.1 only -- public
// exposure is via Caddy's `handle` block matching ONLY
// `POST /{owner}/{repo}(.git)/git-receive-pack` on rithub.dev (see
// /etc/caddy/sites-enabled/rithub-dev.caddy) -- every other git/web/API
// path keeps going straight to the engine (127.0.0.1:3350), unchanged.
module.exports = {
  apps: [
    {
      name: "rithub-agent-gateway",
      cwd: __dirname,
      script: "bin/start.mjs",
      env: {
        NODE_ENV: "production",
        PORT: "3363",
        RITHUB_UPSTREAM_HOST: "127.0.0.1",
        RITHUB_UPSTREAM_PORT: "3350",
        RITHUB_APPROVALS_URL: "http://127.0.0.1:3361",
        RITHUB_BASE_URL: "https://rithub.dev",
        // Same data dir as rithub-approvals -- this service only ever
        // READS agent-session-tokens.json from it, never writes.
        RITHUB_APPROVALS_DATA_DIR: "/var/lib/rithub-approvals/",
        // Push-rate cap enforcement (RIT-ACT, LEADER-RITHUB idea #2,
        // 2026-12-03) -- this service's OWN data dir (writes
        // push-cap-ledger.json, never shared with rithub-approvals's
        // store). 500/hour matches the example number the plan itself
        // names; override per-deployment, not yet per-token (that needs a
        // real settings UI, idea #6, a separate build).
        RITHUB_AGENT_GATEWAY_DATA_DIR: "/var/lib/rithub-agent-gateway/",
        RITHUB_AGENT_PUSH_CAP_PER_HOUR: "500",
      },
      autorestart: true,
      max_restarts: 10,
      min_uptime: "10s",
    },
  ],
};
