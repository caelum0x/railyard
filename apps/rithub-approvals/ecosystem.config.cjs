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
        // Same real engine OAuth2 "Rit CLI" application rithub-device-auth
        // uses for `rit login` (client_id confirmed live, non-confidential/
        // PKCE, now carrying a 3rd redirect_uri for /approvals/oauth/callback
        // -- RIT-ACT gap 2, "no pasted tokens"). Not a secret (public client).
        RITHUB_APPROVALS_OAUTH_CLIENT_ID: "a7e89e94-f193-4c2a-b24c-3f5322e639b0",
        // Idea #6 ("Agent Token Scoped Caps Dashboard", 2026-12-03):
        // src/pushCapUsage.mjs reads apps/rithub-agent-gateway's OWN data
        // dir read-only (its push-cap-ledger.json) to show this hour's
        // real push count next to each token's cap -- this service never
        // writes there. Must match rithub-agent-gateway's own
        // RITHUB_AGENT_GATEWAY_DATA_DIR/RITHUB_AGENT_PUSH_CAP_PER_HOUR
        // (its ecosystem.config.cjs) -- a mismatch here only ever shows a
        // wrong display number, it can't change what's actually enforced.
        RITHUB_AGENT_GATEWAY_DATA_DIR: "/var/lib/rithub-agent-gateway/",
        RITHUB_AGENT_PUSH_CAP_PER_HOUR: "500",
      },
      autorestart: true,
      max_restarts: 10,
      min_uptime: "10s",
    },
  ],
};
