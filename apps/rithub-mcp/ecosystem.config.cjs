// pm2 process definitions for the Rithub MCP server and its agent-PR-loop
// worker. Both bound to 127.0.0.1 only -- public exposure for the HTTP
// server is via the existing Caddy reverse proxy for rithub.dev (see
// /etc/caddy/sites-enabled/rithub-dev.caddy); the worker has no HTTP
// surface at all, it only polls the engine's own loopback API.
module.exports = {
  apps: [
    {
      name: "rithub-mcp",
      cwd: __dirname,
      script: "bin/start.mjs",
      env: {
        NODE_ENV: "production",
        PORT: "3351",
        HOST: "127.0.0.1",
        // Talk to the engine directly on-box, not through the public
        // rithub.dev domain: Cloudflare's edge proxy in front of
        // rithub.dev hard-times-out around ~100s, which a slow
        // repos/migrate call (import_from_github) can exceed even for a
        // small repo (confirmed live, 2026-11-18: a 524 from Cloudflare
        // on a plain octocat/Hello-World migrate). The engine's own port
        // has no such limit.
        RITHUB_BASE_URL: "http://127.0.0.1:3350",
      },
      autorestart: true,
      max_restarts: 10,
      min_uptime: "10s",
    },
    {
      name: "rithub-agent-worker",
      cwd: __dirname,
      script: "bin/agent-worker.mjs",
      env: {
        NODE_ENV: "production",
        RITHUB_BASE_URL: "http://127.0.0.1:3350",
        AGENT_POLL_INTERVAL_MS: "20000",
      },
      autorestart: true,
      max_restarts: 10,
      min_uptime: "10s",
    },
  ],
};
