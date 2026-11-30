// pm2 process definition for Rithub's GitHub-outage protection service
// (RIT-ACT). Bound to 127.0.0.1 only -- public exposure is via Caddy's
// /protect* handle block on rithub.dev (see
// /etc/caddy/sites-enabled/rithub-dev.caddy), same pattern already used
// for /billing*, /mcp*, /agent-tokens*.
const fs = require("node:fs");

// Minimal, dependency-free KEY=VALUE loader -- same /etc/products/*.env
// convention used by rithub-billing/rithub-mcp.
function loadEnvFile(path) {
  try {
    const out = {};
    for (const line of fs.readFileSync(path, "utf8").split("\n")) {
      const match = /^([A-Z0-9_]+)=(.*)$/.exec(line.trim());
      if (match) out[match[1]] = match[2];
    }
    return out;
  } catch {
    return {}; // file not present (e.g. local dev) -- service stays unconfigured, /protect/health reports configured:false.
  }
}

// Reuses the exact same Rithub admin token already minted for rithub-mcp
// (RITHUB_ADMIN_TOKEN) -- same reuse rithub-lifecycle.py already does,
// rather than minting a second admin credential for the same box.
const secrets = loadEnvFile("/etc/products/rithub-mcp.env");

module.exports = {
  apps: [
    {
      name: "rithub-outage-protect",
      cwd: __dirname,
      script: "bin/start.mjs",
      env: {
        NODE_ENV: "production",
        PORT: "3355",
        RITHUB_BASE_URL: "https://rithub.dev",
        RITHUB_API_BASE: "http://127.0.0.1:3350",
        GITEA_DB_CONTAINER: "railyard-gitea-gitea-postgres-1",
        RITHUB_OUTAGE_PROTECT_DATA_DIR: "/var/lib/rithub-outage-protect/",
        RITHUB_ADMIN_TOKEN: secrets.RITHUB_ADMIN_TOKEN || "",
      },
      autorestart: true,
      max_restarts: 10,
      min_uptime: "10s",
    },
  ],
};
