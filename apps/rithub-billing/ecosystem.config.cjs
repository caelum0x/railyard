// pm2 process definition for the Rithub billing service (RIT-MON: checkout
// + Dodo webhook for the self-serve Rithub Pro plan). Bound to 127.0.0.1
// only -- public exposure is via Caddy's /billing* handle block on
// rithub.dev (see /etc/caddy/sites-enabled/rithub-dev.caddy), same pattern
// already used for rithub-mcp's /mcp*, /agent-tokens*, /agent-signup*.
const fs = require("node:fs");

// Minimal, dependency-free KEY=VALUE loader -- same /etc/products/*.env
// convention used by rithub-mcp (see its ecosystem.config.cjs) and other
// services on this box, read at pm2 start/reload time.
function loadEnvFile(path) {
  try {
    const out = {};
    for (const line of fs.readFileSync(path, "utf8").split("\n")) {
      const match = /^([A-Z0-9_]+)=(.*)$/.exec(line.trim());
      if (match) out[match[1]] = match[2];
    }
    return out;
  } catch {
    return {}; // file not present (e.g. local dev) -- billing stays disabled, /billing/health reports configured:false.
  }
}

const secrets = loadEnvFile("/etc/products/rithub-billing.env");

module.exports = {
  apps: [
    {
      name: "rithub-billing",
      cwd: __dirname,
      script: "bin/start.mjs",
      env: {
        NODE_ENV: "production",
        PORT: "3353",
        RITHUB_BILLING_PUBLIC_BASE: "https://rithub.dev",
        ...secrets,
      },
      autorestart: true,
      max_restarts: 10,
      min_uptime: "10s",
    },
  ],
};
