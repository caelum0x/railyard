// pm2 process definition for Rithub's full account export service
// (RIT-RET, queue item 4, 2026-12-01). Bound to 127.0.0.1 only -- public
// exposure is via Caddy's /export* handle block on rithub.dev, same
// pattern as /approvals*/device*/protect*. Holds nothing but a signed-in
// human's own OAuth2 access token (encrypted at rest, same stance as
// apps/rithub-approvals's oauthTokenStore.mjs) and the archives it builds
// with that token -- never a shared/admin credential.
module.exports = {
  apps: [
    {
      name: "rithub-export",
      cwd: __dirname,
      script: "bin/start.mjs",
      env: {
        NODE_ENV: "production",
        PORT: "3365",
        RITHUB_BASE_URL: "https://rithub.dev",
        // Loopback, not the public domain: git clone/fetch for every repo's
        // bundle goes straight to the engine, bypassing Caddy/Cloudflare's
        // edge timeout -- same reasoning as the 2026-11-26 import-timeout
        // fix (plans/railyard.md, "root-caused + fixed why imports hit
        // Cloudflare's edge timeout").
        RITHUB_ENGINE_HOST: "127.0.0.1",
        RITHUB_ENGINE_PORT: "3350",
        RITHUB_EXPORT_DATA_DIR: "/var/lib/rithub-export/",
        RITHUB_EXPORT_ARCHIVE_DIR: "/var/lib/rithub-export/archives/",
        // Same real engine OAuth2 "Rit CLI" application every other
        // rithub-* service uses (client_id confirmed live, non-confidential/
        // PKCE), now carrying a 4th redirect_uri for /export/oauth/callback.
        // Same GRANTED_SCOPE as apps/rithub-device-auth on purpose -- a
        // different scope list on the same app/user hit a real, live
        // "a grant exists with different scope" error while building this
        // (see apps/rithub-approvals/src/giteaOAuth.mjs's header comment).
        RITHUB_EXPORT_OAUTH_CLIENT_ID: "a7e89e94-f193-4c2a-b24c-3f5322e639b0",
        // Retention for the opt-in nightly copy kept on our own side
        // (decided from plans/rithub-docs/architecture/00-overview.md,
        // which names "full account export" but not a retention number) --
        // 7 days, per the task spec's "at least a nightly archive kept for
        // 7 days on our side".
        RITHUB_EXPORT_NIGHTLY_RETENTION_DAYS: "7",
      },
      autorestart: true,
      max_restarts: 10,
      min_uptime: "10s",
    },
  ],
};
