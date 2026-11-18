# rithub-mcp

Streamable-HTTP MCP server for Rithub: one endpoint (`https://rithub.dev/mcp`)
any MCP-capable agent (Claude Code, Cursor, Codex) can point at to work on
Rithub repos -- no per-tool glue code.

Auth is a caller-supplied Rithub access token, sent as
`Authorization: Bearer <token>` on every request. This service holds no
credential of its own; it forwards the token to the Rithub API as-is.

## Run locally

```
npm install
RITHUB_BASE_URL=https://rithub.dev PORT=3399 node bin/start.mjs
```

`GET /healthz` returns `{"ok":true}`. The MCP endpoint is `POST/GET/DELETE /mcp`.

## Production

Runs under pm2 (`ecosystem.config.cjs`), bound to `127.0.0.1:3351` only.
`RITHUB_BASE_URL` is set to `http://127.0.0.1:3350` (the engine's own port)
instead of the public `rithub.dev` domain, because Cloudflare's edge proxy
in front of `rithub.dev` hard-times-out slow requests around ~100s --
`import_from_github` on even a small repo can exceed that. Caddy
(`/etc/caddy/sites-enabled/rithub-dev.caddy`) proxies `/mcp*` on the public
domain to this service.

## Tools

See `src/tools.mjs`. Docs with one-line client config:
`https://rithub.dev/mcp-docs`.

## Tests

```
npm test
```
