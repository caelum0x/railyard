#!/usr/bin/env node
// Rithub's OAuth 2.1 front door for remote MCP clients (RIT-ACT,
// 2026-12-01): today an agent has to open /user/settings/applications,
// generate a token by hand, and paste it into its own MCP config --
// exactly the "forms"/paste-a-secret friction the owner's standing no-
// forms rule exists to remove, and it means `rithub.dev/mcp` doesn't work
// with any MCP client's "just give me a URL" remote-OAuth connect flow
// (Claude Code, Cursor, VS Code, Codex, Gemini CLI...).
//
// The engine's own OAuth2 server (confirmed live, used by rithub-
// approvals/export/device-auth already) does real authorization-code +
// PKCE, but has no public Dynamic Client Registration endpoint (RFC
// 7591) and no path a generic client can discover via RFC 8414/RFC 9728
// metadata -- both of which the MCP Authorization spec
// (2025-06-18 revision) requires for a client to connect with nothing
// more than a URL. This service is a thin OAuth 2.1 AUTHORIZATION SERVER
// (to the MCP client) that is itself an OAuth CLIENT of the engine's real
// OAuth2 app (to Gitea) -- the same "front-door service wraps the
// engine's real OAuth2 flow" shape already used three times over in this
// repo, just facing a different kind of caller:
//
//   MCP client --(DCR, PKCE)--> this service --(engine's real OAuth2,
//     this service's OWN separate PKCE pair)--> the engine --(human
//     signs in + consents once)--> back here --> real engine access
//     token handed to the MCP client as its own Bearer token.
//
// The MCP client never sees the engine's OAuth2 app's client_id, and the
// engine never sees the MCP client's client_id -- two independent PKCE
// pairs, one per hop, bridged by a short-lived server-side record. The
// token the MCP client ends up with IS a real engine access token (not a
// second, parallel token format) -- /mcp's existing Bearer-token check in
// apps/rithub-mcp needed zero changes.
import http from "node:http";
import crypto from "node:crypto";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { newVerifier, challengeFor } from "../src/pkce.mjs";
import { buildAuthorizeUrl, exchangeCode, refreshAccessToken, isConfigured, GRANTED_SCOPE } from "../src/ritOAuth.mjs";
import { registerClient, getClient } from "../src/clientStore.mjs";

const SHELL_HTML = readFileSync(join(dirname(dirname(fileURLToPath(import.meta.url))), "src", "shell.html"), "utf8");

const RITHUB_BASE_URL = (process.env.RITHUB_BASE_URL || "https://rithub.dev").replace(/\/+$/, "");
const SELF_BASE_URL = `${RITHUB_BASE_URL}/mcp-oauth`;

// ---------------------------------------------------------------------------
// Ephemeral, in-memory, single-process state. Both maps are short-lived
// (minutes) one-time handshake state, not account data -- losing them on a
// restart just means an in-flight connect has to be retried, same
// trade-off apps/rithub-device-auth already makes for its device-code
// flow. DCR client registrations (long-lived) are the one thing that's
// actually persisted -- see src/clientStore.mjs.
// ---------------------------------------------------------------------------
const PENDING_TTL_MS = 10 * 60_000;
const CODE_TTL_MS = 2 * 60_000;
const pendingAuthorize = new Map(); // relayState -> { mcpClientId, mcpRedirectUri, mcpState, mcpCodeChallenge, mcpCodeChallengeMethod, ourCodeVerifier, createdAt }
const issuedCodes = new Map(); // ourCode -> { accessToken, refreshToken, expiresIn, mcpClientId, mcpCodeChallenge, createdAt }

function sweep(map, ttlMs) {
  const now = Date.now();
  for (const [key, rec] of map) if (now - rec.createdAt > ttlMs) map.delete(key);
}

function sendJson(res, status, body, extraHeaders = {}) {
  res.writeHead(status, { "content-type": "application/json", "access-control-allow-origin": "*", ...extraHeaders });
  res.end(JSON.stringify(body));
}

function renderShell(title, content) {
  return SHELL_HTML.replaceAll("__RITHUB_PAGE_TITLE__", escapeHtml(title)).replace("__RITHUB_CONTENT__", content);
}

function sendPage(res, status, title, content) {
  res.writeHead(status, { "content-type": "text/html; charset=utf-8" });
  res.end(renderShell(title, content));
}

const ICON_ALERT =
  '<svg class="rithub-mcpoauth-icon is-error" viewBox="0 0 16 16" width="32" height="32" aria-hidden="true"><path fill="currentColor" d="M6.457 1.047c.659-1.234 2.427-1.234 3.086 0l6.082 11.378A1.75 1.75 0 0 1 14.082 15H1.918a1.75 1.75 0 0 1-1.543-2.575Zm1.763.707a.25.25 0 0 0-.44 0L1.698 13.132a.25.25 0 0 0 .22.368h12.164a.25.25 0 0 0 .22-.368Zm.53 3.996v2.5a.75.75 0 0 1-1.5 0v-2.5a.75.75 0 0 1 1.5 0M9 11a1 1 0 1 1-2 0 1 1 0 0 1 2 0"/></svg>';
const ICON_CHECK =
  '<svg class="rithub-mcpoauth-icon is-success" viewBox="0 0 16 16" width="32" height="32" aria-hidden="true"><path fill="currentColor" d="M0 8a8 8 0 1 1 16 0A8 8 0 0 1 0 8m1.5 0a6.5 6.5 0 1 0 13 0 6.5 6.5 0 0 0-13 0m10.28-1.72-4.5 4.5a.75.75 0 0 1-1.06 0l-2-2a.75.75 0 0 1 .018-1.042.75.75 0 0 1 1.042-.018l1.47 1.47 3.97-3.97a.75.75 0 0 1 1.042.018.75.75 0 0 1 .018 1.042"/></svg>';

function errorPage(title, message) {
  return `<div class="rithub-mcpoauth-card">
  ${ICON_ALERT}
  <h1 class="rithub-mcpoauth-title">${escapeHtml(title)}</h1>
  <p class="rithub-mcpoauth-body">${message}</p>
  <a class="ui primary button" href="/mcp-docs">Back to connect instructions</a>
</div>`;
}

function successPage(clientName, redirectTo) {
  return `<meta http-equiv="refresh" content="1;url=${escapeHtml(redirectTo)}">
<div class="rithub-mcpoauth-card">
  ${ICON_CHECK}
  <h1 class="rithub-mcpoauth-title">Connected</h1>
  <p class="rithub-mcpoauth-body">${escapeHtml(clientName)} can now work with your Rithub account. You can close this tab.</p>
  <a class="ui primary button" href="${escapeHtml(redirectTo)}">Continue</a>
</div>
<script>setTimeout(function () { window.location.replace(${JSON.stringify(redirectTo)}); }, 300);</script>`;
}

async function readJsonBody(req) {
  const chunks = [];
  for await (const chunk of req) chunks.push(chunk);
  const text = Buffer.concat(chunks).toString("utf8");
  if (!text) return {};
  const ct = req.headers["content-type"] || "";
  if (ct.includes("application/json")) return JSON.parse(text);
  // OAuth token endpoints conventionally accept x-www-form-urlencoded too.
  return Object.fromEntries(new URLSearchParams(text));
}

// ---------------------------------------------------------------------------
// RFC 9728 Protected Resource Metadata -- tells a client where /mcp's
// authorization server lives. RFC 8414 Authorization Server Metadata --
// tells it this service's own authorize/token/registration endpoints.
// Both served at the exact well-known paths the specs require (routed
// here from rithub.dev's own domain via Caddy, not this service's own
// port directly -- same pattern as every other /well-known static file
// on rithub.dev).
// ---------------------------------------------------------------------------
function protectedResourceMetadata() {
  return {
    resource: `${RITHUB_BASE_URL}/mcp`,
    authorization_servers: [RITHUB_BASE_URL],
    bearer_methods_supported: ["header"],
    resource_documentation: `${RITHUB_BASE_URL}/mcp-docs`,
  };
}

function authorizationServerMetadata() {
  return {
    issuer: RITHUB_BASE_URL,
    authorization_endpoint: `${SELF_BASE_URL}/authorize`,
    token_endpoint: `${SELF_BASE_URL}/token`,
    registration_endpoint: `${SELF_BASE_URL}/register`,
    response_types_supported: ["code"],
    grant_types_supported: ["authorization_code", "refresh_token"],
    code_challenge_methods_supported: ["S256"],
    token_endpoint_auth_methods_supported: ["none"],
    scopes_supported: GRANTED_SCOPE.split(" "),
  };
}

// ---------------------------------------------------------------------------
// POST /mcp-oauth/register -- RFC 7591 Dynamic Client Registration.
// ---------------------------------------------------------------------------
async function handleRegister(req, res) {
  if (req.method === "OPTIONS") {
    res.writeHead(204, { "access-control-allow-origin": "*", "access-control-allow-methods": "POST, OPTIONS", "access-control-allow-headers": "content-type" });
    res.end();
    return;
  }
  if (req.method !== "POST") {
    sendJson(res, 405, { error: "method_not_allowed" });
    return;
  }
  let body;
  try {
    body = await readJsonBody(req);
  } catch {
    sendJson(res, 400, { error: "invalid_client_metadata", error_description: "body was not valid JSON" });
    return;
  }
  try {
    const record = await registerClient({
      redirectUris: body.redirect_uris,
      clientName: body.client_name,
      grantTypes: body.grant_types,
      responseTypes: body.response_types,
    });
    sendJson(res, 201, {
      client_id: record.client_id,
      client_name: record.client_name,
      redirect_uris: record.redirect_uris,
      grant_types: record.grant_types,
      response_types: record.response_types,
      token_endpoint_auth_method: record.token_endpoint_auth_method,
    });
  } catch (err) {
    sendJson(res, 400, { error: "invalid_client_metadata", error_description: err.message });
  }
}

// ---------------------------------------------------------------------------
// GET /mcp-oauth/authorize -- the MCP client sends its own PKCE challenge
// and redirect_uri here. We validate both against the DCR record, then
// start a SEPARATE engine-facing OAuth2 leg with our OWN fresh PKCE pair.
// ---------------------------------------------------------------------------
async function handleAuthorize(req, res, url) {
  const clientId = url.searchParams.get("client_id") || "";
  const redirectUri = url.searchParams.get("redirect_uri") || "";
  const mcpState = url.searchParams.get("state") || "";
  const codeChallenge = url.searchParams.get("code_challenge") || "";
  const codeChallengeMethod = url.searchParams.get("code_challenge_method") || "";
  const responseType = url.searchParams.get("response_type") || "";

  if (!isConfigured()) {
    sendPage(res, 503, "Not configured", errorPage("Not configured", "The MCP OAuth bridge has no RITHUB_MCP_OAUTH_CLIENT_ID set yet."));
    return;
  }
  if (responseType !== "code") {
    sendPage(res, 400, "Unsupported request", errorPage("Unsupported request", "Only <code>response_type=code</code> is supported."));
    return;
  }
  // OAuth 2.1 makes PKCE mandatory for every client, public or
  // confidential -- reject outright rather than silently accepting a
  // no-PKCE request (the old OAuth2 behavior this spec deliberately
  // dropped).
  if (!codeChallenge || codeChallengeMethod !== "S256") {
    sendPage(res, 400, "PKCE required", errorPage("PKCE required", "A <code>code_challenge</code> with <code>code_challenge_method=S256</code> is required."));
    return;
  }
  const client = await getClient(clientId);
  if (!client) {
    sendPage(res, 400, "Unknown client", errorPage("Unknown client", `No client is registered with id <code>${clientId}</code>. Register first at <code>/mcp-oauth/register</code>.`));
    return;
  }
  if (!client.redirect_uris.includes(redirectUri)) {
    sendPage(res, 400, "Redirect mismatch", errorPage("Redirect mismatch", "This redirect_uri was not one given at registration time."));
    return;
  }

  sweep(pendingAuthorize, PENDING_TTL_MS);
  const relayState = crypto.randomBytes(24).toString("base64url");
  const ourCodeVerifier = newVerifier();
  pendingAuthorize.set(relayState, {
    mcpClientId: clientId,
    mcpRedirectUri: redirectUri,
    mcpState,
    mcpCodeChallenge: codeChallenge,
    ourCodeVerifier,
    createdAt: Date.now(),
  });

  res.writeHead(302, { Location: buildAuthorizeUrl({ state: relayState, codeChallenge: challengeFor(ourCodeVerifier) }) });
  res.end();
}

// ---------------------------------------------------------------------------
// GET /mcp-oauth/authorize/callback -- the engine's own real OAuth2
// redirect lands here after the human signs in + consents. Exchanges the
// engine's code for a real access token, mints OUR OWN one-time code for
// the waiting MCP client, and sends it on its way.
// ---------------------------------------------------------------------------
async function handleAuthorizeCallback(req, res, url) {
  const code = url.searchParams.get("code");
  const relayState = url.searchParams.get("state");
  const oauthError = url.searchParams.get("error");
  // The engine's own redirect carries the human-meaningful text in
  // error_description, not error (that's just the OAuth2 error *code*,
  // e.g. "server_error") -- a real bug found live 2026-12-01: this used
  // to pass `oauthError` itself into friendlyOAuthError, so the owner's
  // actual "a grant exists with different scope" failure rendered as the
  // bare word "server_error" on screen, exactly as useless as the stock
  // unstyled page it replaced.
  const oauthErrorDescription = url.searchParams.get("error_description");
  const pending = relayState ? pendingAuthorize.get(relayState) : null;
  if (pending) pendingAuthorize.delete(relayState); // single-use

  if (oauthError || !code || !pending) {
    sendPage(
      res,
      400,
      "Authorize failed",
      errorPage("Couldn't connect", friendlyOAuthError(oauthErrorDescription || oauthError) || "That connect link is no longer valid. Ask the MCP client to connect again."),
    );
    return;
  }

  let exchanged;
  try {
    exchanged = await exchangeCode({ code, codeVerifier: pending.ourCodeVerifier });
  } catch (err) {
    sendPage(res, 502, "Authorize failed", errorPage("Couldn't connect", escapeHtml(String(err?.message || err))));
    return;
  }

  sweep(issuedCodes, CODE_TTL_MS);
  const ourCode = crypto.randomBytes(24).toString("base64url");
  issuedCodes.set(ourCode, {
    accessToken: exchanged.accessToken,
    refreshToken: exchanged.refreshToken,
    expiresIn: exchanged.expiresIn,
    mcpClientId: pending.mcpClientId,
    mcpCodeChallenge: pending.mcpCodeChallenge,
    createdAt: Date.now(),
  });

  const redirect = new URL(pending.mcpRedirectUri);
  redirect.searchParams.set("code", ourCode);
  if (pending.mcpState) redirect.searchParams.set("state", pending.mcpState);

  const client = await getClient(pending.mcpClientId);
  const clientName = client?.client_name || "This MCP client";
  // A styled, screenshot-able "Connected" moment instead of an invisible
  // 302 -- the real redirect (the one the MCP client's own local listener
  // actually needs to complete the flow) still fires on its own right
  // away via the meta-refresh; the visible "you can close this tab"
  // copy is what's left on screen for anyone who glances at the tab
  // before or after it closes itself.
  sendPage(
    res,
    200,
    "Connected",
    successPage(clientName, redirect.toString()),
  );
}

// The engine's OAuth2 error_description values are written for a developer
// reading server logs, not a human on a consent screen -- translate the one
// we know can happen (the exact bug class this service's dedicated OAuth2
// app exists to prevent, live-reproduced 2026-12-01) into plain words, and
// fall back to the raw text (escaped) for anything else so nothing is ever
// silently swallowed.
function friendlyOAuthError(raw) {
  if (!raw) return null;
  if (/different scope/i.test(raw)) {
    return "Your Rithub account already has a connection with a different permission set for this app. Revoke it in Settings &rarr; Applications, then try connecting again.";
  }
  return escapeHtml(raw);
}

function escapeHtml(s) {
  return String(s == null ? "" : s).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);
}

// ---------------------------------------------------------------------------
// POST /mcp-oauth/token -- authorization_code (PKCE-verified against the
// MCP client's OWN code_verifier) or refresh_token (relayed straight to
// the engine).
// ---------------------------------------------------------------------------
async function handleToken(req, res) {
  if (req.method === "OPTIONS") {
    res.writeHead(204, { "access-control-allow-origin": "*", "access-control-allow-methods": "POST, OPTIONS", "access-control-allow-headers": "content-type" });
    res.end();
    return;
  }
  if (req.method !== "POST") {
    sendJson(res, 405, { error: "method_not_allowed" });
    return;
  }
  let body;
  try {
    body = await readJsonBody(req);
  } catch {
    sendJson(res, 400, { error: "invalid_request" });
    return;
  }

  if (body.grant_type === "authorization_code") {
    const record = body.code ? issuedCodes.get(body.code) : null;
    if (record) issuedCodes.delete(body.code); // single-use, whether or not it checks out below
    if (!record) {
      sendJson(res, 400, { error: "invalid_grant", error_description: "unknown or already-used code" });
      return;
    }
    if (body.client_id && body.client_id !== record.mcpClientId) {
      sendJson(res, 400, { error: "invalid_grant", error_description: "client_id does not match the one that started this authorization" });
      return;
    }
    if (!body.code_verifier || challengeFor(body.code_verifier) !== record.mcpCodeChallenge) {
      sendJson(res, 400, { error: "invalid_grant", error_description: "code_verifier does not match the code_challenge from /authorize" });
      return;
    }
    sendJson(res, 200, {
      access_token: record.accessToken,
      token_type: "Bearer",
      scope: GRANTED_SCOPE,
      ...(record.expiresIn ? { expires_in: record.expiresIn } : {}),
      ...(record.refreshToken ? { refresh_token: record.refreshToken } : {}),
    });
    return;
  }

  if (body.grant_type === "refresh_token") {
    if (!body.refresh_token) {
      sendJson(res, 400, { error: "invalid_request", error_description: "refresh_token is required" });
      return;
    }
    try {
      const refreshed = await refreshAccessToken({ refreshToken: body.refresh_token });
      sendJson(res, 200, {
        access_token: refreshed.accessToken,
        token_type: "Bearer",
        scope: GRANTED_SCOPE,
        ...(refreshed.expiresIn ? { expires_in: refreshed.expiresIn } : {}),
        ...(refreshed.refreshToken ? { refresh_token: refreshed.refreshToken } : {}),
      });
    } catch (err) {
      sendJson(res, 400, { error: "invalid_grant", error_description: String(err?.message || err) });
    }
    return;
  }

  sendJson(res, 400, { error: "unsupported_grant_type" });
}

export function createHttpServer() {
  return http.createServer(async (req, res) => {
    try {
      const url = new URL(req.url, "http://internal");
      if (req.method === "GET" && url.pathname === "/healthz") {
        sendJson(res, 200, { ok: true, configured: isConfigured() });
        return;
      }
      if (req.method === "GET" && url.pathname === "/.well-known/oauth-protected-resource") {
        sendJson(res, 200, protectedResourceMetadata());
        return;
      }
      if (req.method === "GET" && url.pathname === "/.well-known/oauth-protected-resource/mcp") {
        sendJson(res, 200, protectedResourceMetadata());
        return;
      }
      if (req.method === "GET" && url.pathname === "/.well-known/oauth-authorization-server") {
        sendJson(res, 200, authorizationServerMetadata());
        return;
      }
      if (url.pathname === "/mcp-oauth/register") {
        await handleRegister(req, res);
        return;
      }
      if (req.method === "GET" && url.pathname === "/mcp-oauth/authorize") {
        await handleAuthorize(req, res, url);
        return;
      }
      if (req.method === "GET" && url.pathname === "/mcp-oauth/authorize/callback") {
        await handleAuthorizeCallback(req, res, url);
        return;
      }
      if (url.pathname === "/mcp-oauth/token") {
        await handleToken(req, res);
        return;
      }
      sendJson(res, 404, { error: "not_found" });
    } catch (err) {
      if (!res.headersSent) sendJson(res, 500, { error: "internal_error", error_description: String(err?.message || err) });
    }
  });
}

export function start(port = Number(process.env.PORT) || 3367, host = process.env.HOST || "127.0.0.1") {
  const server = createHttpServer();
  server.listen(port, host, () => {
    // eslint-disable-next-line no-console
    console.log(`rithub-mcp-oauth listening on http://${host}:${port}`);
  });
  return server;
}

start();
