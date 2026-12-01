// pm2 process definition for Rithub's MCP OAuth 2.1 + DCR bridge
// (RIT-ACT, 2026-12-01). Bound to 127.0.0.1 only -- public exposure is via
// Caddy's /.well-known/oauth-* and /mcp-oauth* handle blocks on
// rithub.dev (see /etc/caddy/sites-enabled/rithub-dev.caddy), same
// pattern already used for /protect*, /billing*, /approvals*, /export*,
// /device*.
module.exports = {
  apps: [
    {
      name: "rithub-mcp-oauth",
      cwd: __dirname,
      script: "bin/start.mjs",
      env: {
        NODE_ENV: "production",
        PORT: "3367",
        RITHUB_BASE_URL: "https://rithub.dev",
        // Client ID of the engine's own real OAuth2 "Rithub for Agents"
        // application (registered 2026-12-01, non-confidential/public
        // client, PKCE -- no secret needed or stored here). Deliberately
        // its OWN app, not the shared "Rit CLI" one (a7e89e94-...) that
        // apps/rithub-device-auth/approvals/export use: a real owner
        // (caelum0x) already had a `rit login` grant against "Rit CLI"
        // with a scope string from before this service existed, and the
        // engine's OAuth2 server hard-errors ("a grant exists with
        // different scope") the moment a second authorize request for
        // the SAME (user, client_id) pair asks for a scope string that
        // doesn't byte-for-byte match that existing grant -- live-
        // reproduced 2026-12-01 the moment the owner tried this feature
        // for real. A dedicated app means this service's grants can never
        // collide with `rit login`'s (or vice versa), for any user, ever
        // -- not just a one-off fix for this one owner account.
        RITHUB_MCP_OAUTH_CLIENT_ID: "6717d838-d138-47a0-ba2e-b34fd482bdea",
        RITHUB_MCP_OAUTH_DATA_DIR: "/var/lib/rithub-mcp-oauth",
      },
      autorestart: true,
      max_restarts: 10,
      min_uptime: "10s",
    },
  ],
};
