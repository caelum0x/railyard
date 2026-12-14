// Scribase Toolgate — open-agentic-web browser runtime.
//
// A plain-JS implementation of the minimum runtime behavior in the
// "Minimum Viable Specification for a Worldwide Agentic Web" (MVP Profile
// 0.3, Cognizant AI Lab / MIT Media Lab Project NANDA / Mozilla Otari /
// AWS): https://github.com/cognizant-ai-labs/agentic-web
//
// What this does, matched to the spec's section numbers:
//  - s3.1 Parse and validate: rejects a malformed network before any model
//    call (missing front agent, duplicate agent names, bad external refs).
//  - s3.1 Run the agent loop: OpenAI-compatible function calling against a
//    visitor-supplied BYOK router, bounded steps/time (s3.1 "Bound
//    execution").
//  - s3.1 Use grounded capabilities: every tool call is a real MCP
//    `tools/call` against Toolgate's live `/mcp` (or a peer's, for a loaded
//    peer network) — never a mock result.
//  - s3.2 Loading a peer agent site: explicit per-origin consent, then
//    fetch + validate the peer's own agent-manifest.json/network, and run
//    it in THIS browser with the caller's own router/key (s4 "Router-only
//    disclosure" — a peer's manifest can never replace the active router
//    or receive the visitor's key).
//  - s4 Pluggable inference / BYOK: router base URL, model and key are
//    read from origin-scoped localStorage only, attached only to requests
//    sent to that router, never put in URLs/manifests/prompts/peer
//    requests (s4 "Credential handling").
//  - s5 Fail closed / observable execution: every contacted origin, tool
//    call and consent decision is appended to the Activity log; a failure
//    stops that invocation rather than being reported as success.
//
// What this intentionally does NOT implement (all explicitly optional in
// the MVP): sly_data (private context) forwarding, coded-tool bundles,
// cross-site browser actions, model-compatibility negotiation. None of
// those are required for MVP conformance (s3.2 "MVP boundary").

const STORE_KEY_TOOLGATE = "toolgate.agentic-web.tg-key.v1";
const STORE_KEY_ROUTER = "toolgate.agentic-web.router.v1";
const MAX_STEPS = 6;
const MAX_EXECUTION_MS = 30000;

const $ = (id) => document.getElementById(id);

// ---------------------------------------------------------------- storage

function loadProfile() {
  let router = {};
  try {
    router = JSON.parse(localStorage.getItem(STORE_KEY_ROUTER) || "{}");
  } catch {
    router = {};
  }
  return {
    toolgateKey: localStorage.getItem(STORE_KEY_TOOLGATE) || "",
    routerBase: router.base || "",
    routerModel: router.model || "",
    routerKey: router.key || "",
  };
}

function saveProfile(p) {
  localStorage.setItem(STORE_KEY_TOOLGATE, p.toolgateKey || "");
  localStorage.setItem(
    STORE_KEY_ROUTER,
    JSON.stringify({ base: p.routerBase || "", model: p.routerModel || "", key: p.routerKey || "" })
  );
}

function clearProfile() {
  localStorage.removeItem(STORE_KEY_TOOLGATE);
  localStorage.removeItem(STORE_KEY_ROUTER);
}

// --------------------------------------------------------------- activity

function activityLine(text) {
  const el = $("activity");
  if (!el) return;
  const line = document.createElement("div");
  line.textContent = `${new Date().toLocaleTimeString()} — ${text}`;
  el.prepend(line);
  while (el.children.length > 40) el.removeChild(el.lastChild);
}

function logMessage(role, text) {
  const el = $("log");
  if (!el) return;
  const div = document.createElement("div");
  div.className = `msg ${role}`;
  div.textContent = text;
  el.appendChild(div);
  el.scrollTop = el.scrollHeight;
}

// ------------------------------------------------------------------ fetch

async function fetchJson(url, opts = {}, timeoutMs = 10000) {
  const ctrl = new AbortController();
  const timer = setTimeout(() => ctrl.abort(), timeoutMs);
  try {
    const resp = await fetch(url, { ...opts, signal: ctrl.signal });
    activityLine(`fetched ${new URL(url, location.href).origin} — ${resp.status}`);
    const body = await resp.json().catch(() => null);
    if (!resp.ok) {
      const err = new Error(`${resp.status} ${resp.statusText}`);
      err.body = body;
      throw err;
    }
    return body;
  } finally {
    clearTimeout(timer);
  }
}

let rpcId = 0;

/** One id per page load: a peer that counts per session (the Guardian's
 * call budget) sees the same visitor session across every call. */
const SESSION_ID = `tg-${Array.from(crypto.getRandomValues(new Uint8Array(12)), (b) => b.toString(16).padStart(2, "0")).join("")}`;

/** The Toolgate key goes only to this page's own origin. */
function keyFor(mcpUrl, profile) {
  return new URL(mcpUrl, location.href).origin === location.origin ? profile.toolgateKey : undefined;
}
async function mcpCall(mcpUrl, method, params, bearerKey) {
  const headers = { "content-type": "application/json" };
  if (bearerKey) headers.authorization = `Bearer ${bearerKey}`;
  const payload = { jsonrpc: "2.0", id: ++rpcId, method, params };
  const data = await fetchJson(mcpUrl, { method: "POST", headers, body: JSON.stringify(payload) });
  if (data && data.error) {
    const err = new Error(data.error.message || "MCP error");
    err.rpcError = data.error;
    throw err;
  }
  return data ? data.result : null;
}

// ------------------------------------------------------- validate & load

/** s3.1 "Parse and validate": reject malformed networks before any model call. */
function validateNetwork(def) {
  if (!def || !Array.isArray(def.tools) || def.tools.length === 0) {
    throw new Error("invalid network: no agent definitions");
  }
  const names = new Set();
  for (const agent of def.tools) {
    if (!agent || typeof agent.name !== "string" || !agent.name) {
      throw new Error("invalid network: an agent is missing its name");
    }
    if (names.has(agent.name)) {
      throw new Error(`invalid network: duplicate agent name "${agent.name}"`);
    }
    names.add(agent.name);
    const fn = agent.function || {};
    if (!agent.description && !fn.description) {
      throw new Error(`invalid network: agent "${agent.name}" has no function description`);
    }
    for (const t of agent.tools || []) {
      if (typeof t === "string") {
        if (!names.has(t) && !def.tools.some((a) => a.name === t)) {
          throw new Error(`invalid network: agent "${agent.name}" references unknown agent "${t}"`);
        }
      } else if (t && typeof t === "object") {
        if (!t.url) throw new Error(`invalid network: agent "${agent.name}" has a tool entry with no url`);
      } else {
        throw new Error(`invalid network: agent "${agent.name}" has a malformed tool entry`);
      }
    }
  }
  return { names };
}

function findAgent(def, name) {
  return (def.tools || []).find((a) => a.name === name);
}

/** Resolve a peer-network reference per spec s3.2 step 1: the final path
 * segment is the network name; everything before it is the site base whose
 * agent-manifest.json is fetched. */
function resolvePeerRef(url) {
  const u = new URL(url);
  const parts = u.pathname.split("/").filter(Boolean);
  const name = parts.pop() || "";
  u.pathname = parts.length ? `/${parts.join("/")}/` : "/";
  return { base: u.toString(), name };
}

async function loadPeerNetwork(refUrl) {
  const { base, name } = resolvePeerRef(refUrl);
  const origin = new URL(base).origin;
  const ok = await requestConsent(origin, `load and run the "${name}" agent network`);
  if (!ok) {
    activityLine(`consent denied: ${origin}`);
    throw new Error("consent denied");
  }
  activityLine(`consent granted: ${origin}`);
  const manifestUrl = new URL("agent-manifest.json", base).toString();
  const manifest = await fetchJson(manifestUrl);
  const entry = (manifest.networks || []).find((n) => n.name === name);
  if (!entry) throw new Error(`peer manifest has no network named "${name}"`);
  const defUrl = new URL(entry.hocon, base).toString();
  const def = await fetchJson(defUrl);
  validateNetwork(def);
  return { name: entry.name, frontMan: entry.front_man, description: entry.description, def, origin };
}

// -------------------------------------------------------------- consent

function requestConsent(origin, purpose) {
  return new Promise((resolve) => {
    const panel = $("consent-panel");
    if (!panel) {
      resolve(window.confirm(`Allow contacting ${origin} to ${purpose}?`));
      return;
    }
    $("consent-text").textContent = `${origin} — ${purpose}`;
    panel.classList.remove("hidden");
    const done = (ok) => {
      panel.classList.add("hidden");
      $("consent-allow").onclick = null;
      $("consent-deny").onclick = null;
      resolve(ok);
    };
    $("consent-allow").onclick = () => done(true);
    $("consent-deny").onclick = () => done(false);
  });
}

// --------------------------------------------------------------- the LLM

function mcpToolsToOpenAiFunctions(mcpTools, allow) {
  return mcpTools
    .filter((t) => !allow || allow.includes(t.name))
    .map((t) => ({
      type: "function",
      function: { name: t.name, description: t.description, parameters: t.inputSchema || { type: "object", properties: {} } },
    }));
}

async function chatCompletion(profile, messages, tools) {
  if (!profile.routerBase || !profile.routerKey) {
    throw new Error("no LLM router configured — open settings and add a BYOK router + key");
  }
  const url = `${profile.routerBase.replace(/\/$/, "")}/chat/completions`;
  const headers = { "content-type": "application/json", authorization: `Bearer ${profile.routerKey}` };
  const body = JSON.stringify({ model: profile.routerModel || "gpt-4o-mini", messages, tools, tool_choice: "auto" });
  const data = await fetchJson(url, { method: "POST", headers, body }, 25000);
  return data.choices[0].message;
}

// ----------------------------------------------------------- agent loop

/** s3.1 "Run the agent loop" + "Bound execution": tool calls + delegation,
 * capped steps and elapsed time, every call going through the network's
 * own declared MCP server (so a peer network's calls reach the PEER's MCP,
 * never Toolgate's — s3.2's "peer uses the caller's router" rule only
 * covers inference, not the peer's own tool capabilities). */
async function runAgentLoop(network, userText, profile) {
  const front = findAgent(network.def, network.frontMan);
  if (!front) throw new Error(`front agent "${network.frontMan}" not found in network`);

  // Every MCP server the front agent declares: its own site's and any peer
  // agent site's (e.g. the Guardian at another origin). Each tool name routes
  // to the server that listed it. The Toolgate key is sent only to this page's
  // own origin, never to a peer (s4: credentials do not transfer).
  const mcpRefs = (front.tools || []).filter((t) => t && typeof t === "object" && t.url);
  const route = new Map();
  let functions = [];
  for (const ref of mcpRefs) {
    activityLine(`listing tools at ${ref.url}`);
    const listed = await mcpCall(ref.url, "tools/list", {}, keyFor(ref.url, profile));
    const tools = ((listed && listed.tools) || []).filter((t) => !route.has(t.name));
    for (const t of tools) route.set(t.name, { url: ref.url, schema: t.inputSchema || {} });
    functions = functions.concat(mcpToolsToOpenAiFunctions(tools, ref.tools));
  }

  const messages = [
    { role: "system", content: front.instructions || front.function?.description || "" },
    { role: "user", content: userText },
  ];

  const deadline = Date.now() + MAX_EXECUTION_MS;
  for (let step = 0; step < MAX_STEPS; step++) {
    if (Date.now() > deadline) throw new Error("execution budget exceeded");
    const msg = await chatCompletion(profile, messages, functions.length ? functions : undefined);
    messages.push(msg);
    if (!msg.tool_calls || msg.tool_calls.length === 0) {
      return msg.content || "";
    }
    for (const call of msg.tool_calls) {
      if (Date.now() > deadline) throw new Error("execution budget exceeded");
      let args = {};
      try {
        args = JSON.parse(call.function.arguments || "{}");
      } catch {
        args = {};
      }
      const target = route.get(call.function.name);
      if (target && target.schema.properties && target.schema.properties.session_id) {
        args = { ...args, session_id: SESSION_ID };
      }
      const where = target ? new URL(target.url).origin : "unknown";
      activityLine(`call ${call.function.name} at ${where} (${JSON.stringify(args)})`);
      let resultText;
      try {
        if (!target) throw new Error(`no MCP server lists tool "${call.function.name}"`);
        const result = await mcpCall(target.url, "tools/call", { name: call.function.name, arguments: args }, keyFor(target.url, profile));
        resultText = JSON.stringify((result && result.structuredContent) ?? result);
      } catch (e) {
        // s5 "Fail closed": a failed tool call is reported to the model as
        // a failure, never silently treated as success.
        resultText = JSON.stringify({ ok: false, error: String(e.message || e) });
      }
      messages.push({ role: "tool", tool_call_id: call.id, content: resultText });
    }
  }
  throw new Error("too many steps without a final answer (composition/step budget)");
}

// -------------------------------------------------------------------- UI

let currentNetwork = null;

async function initDefaultNetwork() {
  const manifest = await fetchJson("/agentic-web/agent-manifest.json");
  const entry = manifest.networks[0];
  const def = await fetchJson(new URL(entry.hocon, location.origin).toString());
  validateNetwork(def);
  currentNetwork = { name: entry.name, frontMan: entry.front_man, description: entry.description, def, origin: location.origin };
  $("network-name").textContent = entry.name;
  $("network-desc").textContent = entry.description;
  const chips = $("sample-chips");
  chips.innerHTML = "";
  for (const q of entry.sample_queries || []) {
    const b = document.createElement("button");
    b.className = "chip";
    b.textContent = q;
    b.onclick = () => {
      $("chat-input").value = q;
      send();
    };
    chips.appendChild(b);
  }
  activityLine(`loaded network "${entry.name}" from ${location.origin}`);
}

async function send() {
  const input = $("chat-input");
  const text = input.value.trim();
  if (!text || !currentNetwork) return;
  input.value = "";
  logMessage("user", text);
  const profile = loadProfile();
  if (!profile.toolgateKey) {
    logMessage("sys", "Add a Toolgate API key in settings first.");
    return;
  }
  try {
    const answer = await runAgentLoop(currentNetwork, text, profile);
    logMessage("agent", answer || "(no answer)");
  } catch (e) {
    logMessage("sys", `failed: ${e.message || e}`);
  }
}

function wireSettings() {
  const profile = loadProfile();
  $("tg-key").value = profile.toolgateKey;
  $("llm-base").value = profile.routerBase;
  $("llm-model").value = profile.routerModel;
  $("llm-key").value = profile.routerKey;

  $("settings-toggle").onclick = () => $("settings").classList.toggle("hidden");
  $("settings-save").onclick = () => {
    saveProfile({
      toolgateKey: $("tg-key").value.trim(),
      routerBase: $("llm-base").value.trim(),
      routerModel: $("llm-model").value.trim(),
      routerKey: $("llm-key").value.trim(),
    });
    activityLine("settings saved (origin-scoped localStorage only)");
  };
  $("settings-clear").onclick = () => {
    clearProfile();
    $("tg-key").value = "";
    $("llm-base").value = "";
    $("llm-model").value = "";
    $("llm-key").value = "";
    activityLine("settings cleared");
  };
}

function wireChat() {
  $("chat-send").onclick = send;
  $("chat-input").addEventListener("keydown", (e) => {
    if (e.key === "Enter") send();
  });
}

function wirePeer() {
  $("peer-load").onclick = async () => {
    const url = $("peer-url").value.trim();
    if (!url) return;
    try {
      const peer = await loadPeerNetwork(url);
      currentNetwork = peer;
      $("network-name").textContent = peer.name;
      $("network-desc").textContent = peer.description || `loaded from ${peer.origin}`;
      $("sample-chips").innerHTML = "";
      activityLine(`switched to peer network "${peer.name}" from ${peer.origin}`);
    } catch (e) {
      activityLine(`peer load failed: ${e.message || e}`);
    }
  };
}

window.addEventListener("DOMContentLoaded", () => {
  wireSettings();
  wireChat();
  wirePeer();
  initDefaultNetwork().catch((e) => {
    $("network-desc").textContent = `failed to load the published network: ${e.message || e}`;
  });
});
