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
const PRE_AUTH_TTL_MS = 10 * 60_000;
// preAuthorize: our OWN "Connect X to Rithub?" interstitial's pending state,
// keyed by a one-time preAuthId -- GET /authorize renders the page and
// stores one of these; POST /authorize/confirm reads+deletes it (RIT-BRD
// 2026-12-01, lead review: "name the real client from registration,
// Allow/Cancel, no stock-page detour" -- see handleAuthorize below for why
// this has to be a page of OUR OWN rather than the engine's).
const preAuthorize = new Map(); // preAuthId -> { mcpClientId, mcpRedirectUri, mcpState, mcpCodeChallenge, mcpCodeChallengeMethod, clientName, createdAt }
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

const NAV_SIGNED_OUT = `<a class="item rithub-navbar-signup" href="/user/sign_up" title="Sign up"><svg viewBox="0 0 16 16" class="svg octicon-person" aria-hidden="true" width="16" height="16"><path d="M10.561 8.073a6 6 0 0 1 3.432 5.142.75.75 0 1 1-1.498.07 4.5 4.5 0 0 0-8.99 0 .75.75 0 0 1-1.498-.07 6 6 0 0 1 3.431-5.142 3.999 3.999 0 1 1 5.123 0M10.5 5a2.5 2.5 0 1 0-5 0 2.5 2.5 0 0 0 5 0"/></svg><span class="rithub-navbar-cta-text">Sign up</span></a>
		<a class="item rithub-navbar-signin" rel="nofollow" href="/user/login" title="Sign in"><svg viewBox="0 0 16 16" class="svg octicon-sign-in" aria-hidden="true" width="16" height="16"><path d="M2 2.75C2 1.784 2.784 1 3.75 1h2.5a.75.75 0 0 1 0 1.5h-2.5a.25.25 0 0 0-.25.25v10.5c0 .138.112.25.25.25h2.5a.75.75 0 0 1 0 1.5h-2.5A1.75 1.75 0 0 1 2 13.25Zm6.56 4.5h5.69a.75.75 0 0 1 0 1.5H8.56l1.97 1.97a.749.749 0 0 1-.326 1.275.75.75 0 0 1-.734-.215L6.22 8.53a.75.75 0 0 1 0-1.06l3.25-3.25a.749.749 0 0 1 1.275.326.75.75 0 0 1-.215.734Z"/></svg><span class="rithub-navbar-cta-text">Sign in</span></a>`;
const NAV_SIGNED_IN = `<a class="item" href="/user/settings/applications" title="Account"><svg viewBox="0 0 16 16" class="svg octicon-person" aria-hidden="true" width="16" height="16"><path d="M10.561 8.073a6 6 0 0 1 3.432 5.142.75.75 0 1 1-1.498.07 4.5 4.5 0 0 0-8.99 0 .75.75 0 0 1-1.498-.07 6 6 0 0 1 3.431-5.142 3.999 3.999 0 1 1 5.123 0M10.5 5a2.5 2.5 0 1 0-5 0 2.5 2.5 0 0 0 5 0"/></svg><span class="rithub-navbar-cta-text">Account</span></a>`;

// RIT-BRD 2026-12-01 (lead review: "the consent screenshot shows 'Sign
// in' in the header, odd on a page that needs an account"): this service
// never reads or validates the real session cookie (by design -- it only
// ever mediates a redirect, see the top-of-file note on why) but checking
// whether ONE IS PRESENT AT ALL is a cheap, purely cosmetic heuristic for
// which nav state to render, not a security decision -- nothing here
// acts on the cookie's value, and a wrong guess (an expired/invalid
// cookie that's still present) only ever shows the wrong nav link, never
// a wrong authorization outcome.
function looksSignedIn(req) {
  const cookie = req?.headers?.cookie || "";
  return /(?:^|;\s*)rithub_session=[^;]+/.test(cookie);
}

function renderShell(title, content, req) {
  return SHELL_HTML.replaceAll("__RITHUB_PAGE_TITLE__", escapeHtml(title))
    .replace("__RITHUB_CONTENT__", content)
    .replace("__RITHUB_NAV_RIGHT__", looksSignedIn(req) ? NAV_SIGNED_IN : NAV_SIGNED_OUT);
}

function sendPage(res, status, title, content, req) {
  res.writeHead(status, { "content-type": "text/html; charset=utf-8" });
  res.end(renderShell(title, content, req));
}

// RIT-BRD 2026-12-01 (lead review): neither icon reads as a destructive/
// red error now -- "alert" uses the same neutral secondary-text color as
// everything else on the card (an outline triangle, not a filled red
// one), "check"/"allow" are the one spot of real accent color (green for
// a completed connection, the site's own near-black primary for the
// consent "Allow" button -- see .rithub-mcpoauth-actions .ui.primary
// button in theme-rithub.css, not a one-off color here).
const ICON_ALERT =
  '<svg class="rithub-mcpoauth-icon" viewBox="0 0 16 16" width="32" height="32" aria-hidden="true"><path fill="currentColor" d="M6.457 1.047c.659-1.234 2.427-1.234 3.086 0l6.082 11.378A1.75 1.75 0 0 1 14.082 15H1.918a1.75 1.75 0 0 1-1.543-2.575Zm1.763.707a.25.25 0 0 0-.44 0L1.698 13.132a.25.25 0 0 0 .22.368h12.164a.25.25 0 0 0 .22-.368Zm.53 3.996v2.5a.75.75 0 0 1-1.5 0v-2.5a.75.75 0 0 1 1.5 0M9 11a1 1 0 1 1-2 0 1 1 0 0 1 2 0"/></svg>';
const ICON_CHECK =
  '<svg class="rithub-mcpoauth-icon is-success" viewBox="0 0 16 16" width="32" height="32" aria-hidden="true"><path fill="currentColor" d="M0 8a8 8 0 1 1 16 0A8 8 0 0 1 0 8m1.5 0a6.5 6.5 0 1 0 13 0 6.5 6.5 0 0 0-13 0m10.28-1.72-4.5 4.5a.75.75 0 0 1-1.06 0l-2-2a.75.75 0 0 1 .018-1.042.75.75 0 0 1 1.042-.018l1.47 1.47 3.97-3.97a.75.75 0 0 1 1.042.018.75.75 0 0 1 .018 1.042"/></svg>';
const ICON_CHECK_SMALL =
  '<svg viewBox="0 0 16 16" width="16" height="16" aria-hidden="true"><path fill="currentColor" d="M0 8a8 8 0 1 1 16 0A8 8 0 0 1 0 8m1.5 0a6.5 6.5 0 1 0 13 0 6.5 6.5 0 0 0-13 0m10.28-1.72-4.5 4.5a.75.75 0 0 1-1.06 0l-2-2a.75.75 0 0 1 .018-1.042.75.75 0 0 1 1.042-.018l1.47 1.47 3.97-3.97a.75.75 0 0 1 1.042.018.75.75 0 0 1 .018 1.042"/></svg>';

// RIT-BRD 2026-12-01 (lead review, "make the error button Try again and
// restart the authorize flow" / "not a dead-end telling users to go
// revoke things"): when retryUrl is given, the error is something a plain
// retry of the SAME connect attempt can plausibly get past (an expired
// one-time code, an engine hiccup) -- "Try again" re-runs
// /mcp-oauth/authorize from scratch with the exact same MCP-client
// params. When it's null (the original relay state is gone -- nothing
// left to rebuild a retry from) the only honest option is back to the
// docs.
// RIT-BRD 2026-12-01 (lead review: "the button still says Back to connect
// instructions; it should be Try again and restart authorize"): always
// labeled Try again now, whether or not we have enough left over to
// rebuild the exact same MCP-client request (retryUrl) -- when we don't
// (an already-spent or unrecognized link, nothing to restart with), the
// next best "try again" is /mcp-docs, where every client's connect
// action lives one click away; that's still "try again", just a level
// up, not a dead end with different words.
function errorPage(title, message, retryUrl) {
  const action = `<a class="ui primary button" href="${escapeHtml(retryUrl || "/mcp-docs")}">Try again</a>`;
  return `<div class="rithub-mcpoauth-card">
  ${ICON_ALERT}
  <h1 class="rithub-mcpoauth-title">${escapeHtml(title)}</h1>
  <p class="rithub-mcpoauth-body">${message}</p>
  <div class="rithub-mcpoauth-actions">${action}</div>
</div>`;
}

// RIT-BRD 2026-12-01 (lead review, "the success Continue button is
// pointless"): the real redirect back to the MCP client's own
// redirect_uri already fires on its own (meta-refresh + a short JS
// timer, both still present) -- there is nothing left for a button to
// do, so this is plain text, not a dead click.
function successPage(clientName, redirectTo) {
  return `<meta http-equiv="refresh" content="1;url=${escapeHtml(redirectTo)}">
<div class="rithub-mcpoauth-card">
  ${ICON_CHECK}
  <h1 class="rithub-mcpoauth-title">Connected</h1>
  <p class="rithub-mcpoauth-body">${escapeHtml(clientName)} can now work with your Rithub account. You can close this tab.</p>
</div>
<script>setTimeout(function () { window.location.replace(${JSON.stringify(redirectTo)}); }, 300);</script>`;
}

// RIT-BRD 2026-12-01 (lead review, "name the real client, not 'Rithub for
// Agents'; one plain summary line + folded details; Allow/Cancel"): our
// OWN consent interstitial, shown before the engine ever sees the
// request. The engine's OAuth2 app backing every MCP connection is
// always the same one ("Rithub for Agents"), so its own grant.tmpl page
// can only ever show that app's name -- it has no notion of the MCP
// client (Claude Code, Cursor, ...) sitting in front of it. This page is
// what makes the real client name show up at all, and -- since the
// engine silently skips its own consent screen once a matching-scope
// grant already exists for the account (stock behavior, confirmed) -- is
// the ONLY screen a user sees for every MCP connection after their
// account's first ever one.
function consentPage(clientName, preAuthId) {
  return `<div class="rithub-mcpoauth-card">
  <h1 class="rithub-mcpoauth-title">Connect ${escapeHtml(clientName)} to Rithub?</h1>
  <p class="rithub-mcpoauth-summary">Lets it read and write your repos, issues and packages.</p>
  <details class="rithub-mcpoauth-detail"><summary>What this includes</summary><p>${GRANTED_SCOPE.split(" ").map((s) => `<code>${escapeHtml(s)}</code>`).join(" ")}</p></details>
  <form method="post" action="/mcp-oauth/authorize/confirm" class="rithub-mcpoauth-actions">
    <input type="hidden" name="pre_auth_id" value="${escapeHtml(preAuthId)}">
    <button type="submit" name="decision" value="allow" class="ui primary button">${ICON_CHECK_SMALL} Allow</button>
    <button type="submit" name="decision" value="deny" class="ui basic button">Cancel</button>
  </form>
</div>`;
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
// show OUR OWN "Connect {client} to Rithub?" page (see consentPage above
// for why this can't just be the engine's own template). Allow/Cancel on
// that page is what actually starts the engine-facing OAuth2 leg, in
// handleAuthorizeConfirm below.
// ---------------------------------------------------------------------------
async function handleAuthorize(req, res, url) {
  const clientId = url.searchParams.get("client_id") || "";
  const redirectUri = url.searchParams.get("redirect_uri") || "";
  const mcpState = url.searchParams.get("state") || "";
  const codeChallenge = url.searchParams.get("code_challenge") || "";
  const codeChallengeMethod = url.searchParams.get("code_challenge_method") || "";
  const responseType = url.searchParams.get("response_type") || "";

  if (!isConfigured()) {
    sendPage(res, 503, "Not configured", errorPage("Not configured", "The MCP OAuth bridge has no RITHUB_MCP_OAUTH_CLIENT_ID set yet."), req);
    return;
  }
  if (responseType !== "code") {
    sendPage(res, 400, "Unsupported request", errorPage("Unsupported request", "Only <code>response_type=code</code> is supported."), req);
    return;
  }
  // OAuth 2.1 makes PKCE mandatory for every client, public or
  // confidential -- reject outright rather than silently accepting a
  // no-PKCE request (the old OAuth2 behavior this spec deliberately
  // dropped).
  if (!codeChallenge || codeChallengeMethod !== "S256") {
    sendPage(res, 400, "PKCE required", errorPage("PKCE required", "A <code>code_challenge</code> with <code>code_challenge_method=S256</code> is required."), req);
    return;
  }
  const client = await getClient(clientId);
  if (!client) {
    sendPage(res, 400, "Unknown client", errorPage("Unknown client", `No client is registered with id <code>${clientId}</code>. Register first at <code>/mcp-oauth/register</code>.`), req);
    return;
  }
  if (!client.redirect_uris.includes(redirectUri)) {
    sendPage(res, 400, "Redirect mismatch", errorPage("Redirect mismatch", "This redirect_uri was not one given at registration time."), req);
    return;
  }

  sweep(preAuthorize, PRE_AUTH_TTL_MS);
  const preAuthId = crypto.randomBytes(24).toString("base64url");
  preAuthorize.set(preAuthId, {
    mcpClientId: clientId,
    mcpRedirectUri: redirectUri,
    mcpState,
    mcpCodeChallenge: codeChallenge,
    clientName: client.client_name || "This app",
    createdAt: Date.now(),
  });

  sendPage(res, 200, `Connect ${client.client_name || "this app"}`, consentPage(client.client_name || "this app", preAuthId), req);
}

// ---------------------------------------------------------------------------
// POST /mcp-oauth/authorize/confirm -- Allow/Cancel from our own consent
// page above. Cancel needs no engine round trip at all (the user never
// told US to touch their Rithub account, so there is nothing to undo);
// Allow is the exact redirect-to-engine step /mcp-oauth/authorize used to
// do immediately, now gated on the real click.
// ---------------------------------------------------------------------------
async function handleAuthorizeConfirm(req, res) {
  let body;
  try {
    body = await readJsonBody(req);
  } catch {
    sendPage(res, 400, "Couldn't connect", errorPage("Couldn't connect", "That connect link is no longer valid. Ask the MCP client to connect again.", null), req);
    return;
  }
  const preAuthId = body.pre_auth_id || "";
  const pre = preAuthId ? preAuthorize.get(preAuthId) : null;
  if (pre) preAuthorize.delete(preAuthId); // single-use
  if (!pre) {
    sendPage(res, 400, "Couldn't connect", errorPage("Couldn't connect", "That connect link is no longer valid. Ask the MCP client to connect again.", null), req);
    return;
  }

  if (body.decision !== "allow") {
    const redirect = new URL(pre.mcpRedirectUri);
    redirect.searchParams.set("error", "access_denied");
    if (pre.mcpState) redirect.searchParams.set("state", pre.mcpState);
    res.writeHead(302, { Location: redirect.toString() });
    res.end();
    return;
  }

  sweep(pendingAuthorize, PENDING_TTL_MS);
  const relayState = crypto.randomBytes(24).toString("base64url");
  const ourCodeVerifier = newVerifier();
  pendingAuthorize.set(relayState, {
    mcpClientId: pre.mcpClientId,
    mcpRedirectUri: pre.mcpRedirectUri,
    mcpState: pre.mcpState,
    mcpCodeChallenge: pre.mcpCodeChallenge,
    ourCodeVerifier,
    createdAt: Date.now(),
  });

  const engineAuthorizeUrl = buildAuthorizeUrl({ state: relayState, codeChallenge: challengeFor(ourCodeVerifier) });
  sendPage(res, 200, "Connecting", bridgePage(engineAuthorizeUrl), req);
}

// RIT-BRD 2026-12-01 (lead review, "no duplicate consent screen"): the
// engine's OWN OAuth2 app behind every MCP connection is one we own
// ("Rithub for Agents", fixed scope, never a third party) -- its own
// "Authorize ... to access your account?" page asks the exact same
// question our own consentPage() above just got a real human click on,
// in confusing generic engine language ("Rithub for Agents" instead of
// the real MCP client name). Rather than show it a second time, the
// browser itself (which holds the real session cookie this service
// never touches) fetches it, lifts its CSRF token, and submits the same
// "granted=true" a visible click would have, same-origin, same cookie,
// same real POST /login/oauth/grant the engine always required --
// nothing here skips a real authorization step, it just stops asking the
// human about it a second time in the wrong words. Any failure at any
// step (CSRF not found, non-OK response, network error) falls back to a
// full navigation to the engine's own real page -- worse UX, never a
// dead end.
function bridgePage(engineAuthorizeUrl) {
  return `<div class="rithub-mcpoauth-card">
  <h1 class="rithub-mcpoauth-title">Connecting&hellip;</h1>
  <p class="rithub-mcpoauth-body">One moment.</p>
</div>
<script>
(function () {
  var engineUrl = ${JSON.stringify(engineAuthorizeUrl)};
  function fallback() { window.location.replace(engineUrl); }
  fetch(engineUrl, { credentials: "same-origin" })
    .then(function (r) { if (!r.ok) throw new Error("engine authorize page: " + r.status); return r.text(); })
    .then(function (html) {
      var m = html.match(/name="_csrf" value="([^"]+)"/);
      var clientId = html.match(/name="client_id" value="([^"]+)"/);
      var state = html.match(/name="state" value="([^"]+)"/);
      var scope = html.match(/name="scope" value="([^"]+)"/);
      var redirectUri = html.match(/name="redirect_uri" value="([^"]+)"/);
      if (!m || !clientId || !state || !scope || !redirectUri) throw new Error("engine consent form not found");
      var form = new URLSearchParams();
      form.set("_csrf", m[1]);
      form.set("client_id", clientId[1]);
      form.set("state", state[1]);
      form.set("scope", scope[1]);
      form.set("nonce", "");
      form.set("redirect_uri", redirectUri[1]);
      form.set("granted", "true");
      return fetch("/login/oauth/grant", { method: "POST", credentials: "same-origin", redirect: "follow", headers: { "content-type": "application/x-www-form-urlencoded" }, body: form.toString() });
    })
    .then(function (r) { if (!r.ok) throw new Error("grant: " + r.status); return r.text(); })
    .then(function (html) {
      document.open();
      document.write(html);
      document.close();
    })
    .catch(fallback);
})();
</script>`;
}

// Rebuilds the exact /mcp-oauth/authorize URL a "Try again" button needs
// to restart the flow from scratch for the same MCP client -- same
// params it originally sent us, nothing remembered server-side beyond
// what's already in `pending`.
function retryAuthorizeUrl(pending) {
  if (!pending) return null;
  const retry = new URL(`${SELF_BASE_URL}/authorize`);
  retry.searchParams.set("response_type", "code");
  retry.searchParams.set("client_id", pending.mcpClientId);
  retry.searchParams.set("redirect_uri", pending.mcpRedirectUri);
  if (pending.mcpState) retry.searchParams.set("state", pending.mcpState);
  retry.searchParams.set("code_challenge", pending.mcpCodeChallenge);
  retry.searchParams.set("code_challenge_method", "S256");
  return retry.toString();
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
  // Not deleted here on purpose (RIT-BRD 2026-12-01, "Try again restarts
  // the authorize flow"): a failed leg still has everything needed to
  // rebuild a fresh /mcp-oauth/authorize call for the SAME MCP client,
  // so it stays in the map (natural TTL sweep cleans it up either way)
  // until the one path that actually finishes using it, below.
  const pending = relayState ? pendingAuthorize.get(relayState) : null;

  if (oauthError || !code || !pending) {
    sendPage(
      res,
      400,
      "Couldn't connect",
      errorPage("Couldn't connect", friendlyOAuthError(oauthErrorDescription || oauthError), retryAuthorizeUrl(pending)),
    );
    return;
  }

  let exchanged;
  try {
    exchanged = await exchangeCode({ code, codeVerifier: pending.ourCodeVerifier });
  } catch (err) {
    // eslint-disable-next-line no-console
    console.error("rithub-mcp-oauth: engine code exchange failed:", err?.message || err);
    sendPage(res, 502, "Couldn't connect", errorPage("Couldn't connect", "Something went wrong finishing the connection.", retryAuthorizeUrl(pending)), req);
    return;
  }
  pendingAuthorize.delete(relayState); // single-use, now that it's actually spent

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
// RIT-BRD 2026-12-01 (lead review, "must not tell users to go revoke
// things in Settings: make the scope-mismatch case impossible or recover
// automatically"): the scope string this service ever requests from the
// engine is the single hardcoded GRANTED_SCOPE constant -- never user-
// supplied, never varies by MCP client or request -- so every authorize
// call this service makes for its one dedicated engine app ("Rithub for
// Agents") asks for the exact same scope, every time, by construction.
// That's what makes a same-app "a grant exists with different scope"
// 400 structurally unreachable now (it's exactly the bug class the
// dedicated-app fix retired, confirmed live 2026-12-01): the only way
// back here is if GRANTED_SCOPE itself is ever widened in code, a change
// under our own control, not the user's -- so there is nothing
// actionable to tell a real user, and "Try again" (a fresh connect
// attempt) is the honest, generic recovery for any engine-side error
// that reaches this page at all.
function friendlyOAuthError(raw) {
  if (!raw) return "That connect link is no longer valid.";
  if (/different scope/i.test(raw)) {
    // eslint-disable-next-line no-console
    console.error("rithub-mcp-oauth: unexpected same-app scope mismatch (should be unreachable):", raw);
    return "Something changed about this connection on our end.";
  }
  // eslint-disable-next-line no-console
  console.error("rithub-mcp-oauth: engine returned an OAuth error:", raw);
  return "Something went wrong finishing the connection.";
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
      if (req.method === "POST" && url.pathname === "/mcp-oauth/authorize/confirm") {
        await handleAuthorizeConfirm(req, res);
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
