// pm2 process definition for Rithub's device-code sign-in service
// (RIT-ACT, 2026-12-01). Bound to 127.0.0.1 only -- public exposure is via
// Caddy's /device* and /api/rit/device/* handle blocks on rithub.dev (see
// /etc/caddy/sites-enabled/rithub-dev.caddy), same pattern already used
// for /protect*, /billing*, /mcp*.
module.exports = {
  apps: [
    {
      name: "rithub-device-auth",
      cwd: __dirname,
      script: "bin/start.mjs",
      env: {
        NODE_ENV: "production",
        PORT: "3357",
        RITHUB_BASE_URL: "https://rithub.dev",
        // Client ID of the engine's own real OAuth2 "Rit CLI" application
        // (non-confidential/public client, PKCE -- no secret needed or
        // stored here). Registered 2026-11-18, confirmed live 2026-12-01.
        RITHUB_DEVICE_OAUTH_CLIENT_ID: "a7e89e94-f193-4c2a-b24c-3f5322e639b0",
      },
      autorestart: true,
      max_restarts: 10,
      min_uptime: "10s",
    },
  ],
};
