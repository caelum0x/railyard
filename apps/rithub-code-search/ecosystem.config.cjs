// pm2 process definition for Rithub code search. Bound to 127.0.0.1 only --
// public exposure is via Caddy's /code-search* handle block on rithub.dev,
// same pattern as /limits*, /protect*, /export*.
module.exports = {
  apps: [
    {
      name: "rithub-code-search",
      cwd: __dirname,
      script: "bin/start.mjs",
      env: {
        NODE_ENV: "production",
        PORT: "3371",
        RITHUB_BASE_URL: "https://rithub.dev",
        RITHUB_APP_CONTAINER: "rithub-server-app",
        RITHUB_REPO_ROOT: "/data/git/repositories",
      },
      autorestart: true,
      max_restarts: 10,
      min_uptime: "10s",
    },
  ],
};
