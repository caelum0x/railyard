// pm2 process definition for Rithub vibe-coding security presets (RIT-BRD).
// Bound to 127.0.0.1 only -- public exposure is via Caddy's
// /security-presets* handle block on rithub.dev, same pattern as
// /code-search*, /limits*, /protect*.
module.exports = {
  apps: [
    {
      name: "rithub-security-presets",
      cwd: __dirname,
      script: "bin/start.mjs",
      env: {
        NODE_ENV: "production",
        PORT: "3375",
        RITHUB_BASE_URL: "https://rithub.dev",
        RITHUB_APP_CONTAINER: "rithub-server-app",
        RITHUB_REPO_ROOT: "/data/git/repositories",
        RITHUB_PRESETS_DIR: "/srv/rithub-server/custom/presets",
      },
      autorestart: true,
      max_restarts: 10,
      min_uptime: "10s",
    },
  ],
};
