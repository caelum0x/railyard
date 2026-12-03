# Toolgate for Jira (Forge app) — Codegeist 2026

A real Atlassian Forge app that lets a Jira issue pull external context
through [Scribase Toolgate](https://toolgate.scribase.com)'s live, deployed
tool catalog, and exposes the same capability as 3 Rovo MCP tools.

**Category:** Apps for Software Teams. **Also entered for:** Best app with
Atlassian MCP (uses the `rovo:mcp` module).

## What it does

1. **Issue panel** (`jira:issuePanel`) — on any Jira issue, pick a real
   Toolgate tool (`web.read.readable` to fetch a URL as text, or
   `company.lei.lookup` to resolve a company's real GLEIF legal-entity
   record), run it against text from the issue, and post the real result as
   a comment via the Jira REST API.
2. **Rovo MCP tools** (`rovo:mcp`, 3 actions) — the same backend wired as
   MCP tools any Rovo Studio agent or third-party MCP client can call once
   an admin enables MCP exposure for this app, at
   `https://mcp.atlassian.com/forge/<appId>`:
   - `search_toolgate_catalog` — keyword search over Toolgate's real, live
     `/v1/catalog`.
   - `call_toolgate_tool` — calls any one real Toolgate tool by id
     (`POST /v1/tools/:id/call`) with a JSON input and returns its real
     output and cost.
   - `summarize_issue_with_context` — reads a real Jira issue, finds a URL
     in it, fetches that page through Toolgate's `web.read.readable`
     (or a Wikipedia summary when no URL is present), and returns the issue
     plus the real fetched context.

Toolgate is Scribase's real tool-gateway product: a schema-typed catalog of
23 tools (7 own-product, 16 free/public) behind one API, with per-call
pricing and billing. This app calls its **already-live public API** — it
does not reimplement, mock or wrap a fake version of it. The Rust source for
Toolgate lives at `../toolgate` in this same repo and is unmodified by this
app.

## Why this isn't a shallow wrapper

- The issue panel and the 3 MCP tools share one real backend
  (`src/toolgateClient.js`, `src/jiraClient.js`) — no hardcoded demo path.
- `call_toolgate_tool` accepts *any* tool id from the catalog, not one fixed
  tool; `search_toolgate_catalog` fetches the catalog live on every call so
  it can never drift from what Toolgate actually serves.
- A Toolgate API key is auto-provisioned per installation via Toolgate's
  real self-serve `POST /v1/auth/signup` and cached in Forge app storage —
  no pre-shared secret baked into the app.
- Errors (e.g. a real `402 insufficient_balance` from a paid tool with no
  balance) are surfaced to the caller, not swallowed.

## Layout

```
manifest.yml           jira:issuePanel + rovo:mcp + action/function modules,
                        external.fetch.backend permission for
                        toolgate.scribase.com
src/toolgateClient.js   real Toolgate HTTP client (signup, catalog, call)
src/jiraClient.js       real Jira REST helpers (issue fields, post comment)
src/resolvers.js        backend resolver for the issue panel's invoke() calls
src/actions.js          the 3 function handlers behind the rovo:mcp actions
src/frontend/index.jsx  UI Kit (render: native) issue-panel component
```

## Build & deploy

Always invoke Atlassian's Forge CLI via `npx -y @forge/cli@latest ...` on
this machine — `~/.cargo/bin/forge` on `PATH` is an unrelated Rust CLI tool
also named `forge`.

```bash
npx -y @forge/cli@latest login     # Atlassian developer account, OAuth — owner-only
npx -y @forge/cli@latest lint
npx -y @forge/cli@latest register  # first time only: writes app.id into manifest.yml
npx -y @forge/cli@latest deploy
npx -y @forge/cli@latest install --upgrade   # on a Jira Cloud dev site
```

No local build step beyond these commands: Forge's own CLI bundles
`src/frontend/index.jsx` and the backend functions; there is no local
Jira/Confluence simulator and no webpack config to maintain here.

After install, an org admin enables MCP exposure for this app (Rovo
settings in Jira admin) to make the 3 tools reachable at
`https://mcp.atlassian.com/forge/<appId>`.
