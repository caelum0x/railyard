// Wraps a rithubApi client so every request made with an agent-scoped
// (`rtat_...`) token is checked against its bound repo + scope before it
// reaches the real Rithub API. A caller's own full Rithub token never goes
// through this wrapper -- it keeps its native permissions unchanged.
export class ScopeError extends Error {}

// Resolving the caller's own login is harmless, read-only, and needed by
// several tools (mint_agent_token, enable_agent_on_repo, ...) regardless of
// which repo a token is bound to.
const SAFE_SELF_PATHS = new Set(["/user"]);

// POST paths a "pr" (read + minimal write) scope may hit, matched against
// the templated path with {owner}/{repo} already substituted in.
function prWriteAllowed(path) {
  return (
    /^\/repos\/[^/]+\/[^/]+\/contents$/.test(path) ||
    /^\/repos\/[^/]+\/[^/]+\/pulls$/.test(path) ||
    /^\/repos\/[^/]+\/[^/]+\/issues$/.test(path) ||
    /^\/repos\/[^/]+\/[^/]+\/issues\/\d+\/comments$/.test(path) ||
    /^\/repos\/[^/]+\/[^/]+\/labels$/.test(path)
  );
}

// Never allowed even under "full" scope -- a hard rail against an agent
// (or a bug in the fix-generation prompt) deleting or transferring the one
// repo it is scoped to, or changing its settings.
function alwaysDenied(path, method) {
  if (method === "DELETE" && /^\/repos\/[^/]+\/[^/]+$/.test(path)) return true;
  if (/^\/repos\/[^/]+\/[^/]+\/transfer$/.test(path)) return true;
  if (/^\/repos\/[^/]+\/[^/]+\/settings$/.test(path)) return true;
  return false;
}

function pathInRepo(path, repoOwner, repoName) {
  const prefix = `/repos/${repoOwner}/${repoName}`;
  return path === prefix || path.startsWith(`${prefix}/`);
}

/** Throws ScopeError if `method path` is not allowed for this binding. Returns (void) otherwise. */
export function checkScope({ repoOwner, repoName, scope }, method, path) {
  if (method === "GET" && SAFE_SELF_PATHS.has(path)) return;
  if (!pathInRepo(path, repoOwner, repoName)) {
    throw new ScopeError(`This agent token is scoped to ${repoOwner}/${repoName} only; ${method} ${path} is outside that repo.`);
  }
  if (alwaysDenied(path, method)) {
    throw new ScopeError(`${method} ${path} is never allowed for an agent-scoped token, regardless of scope.`);
  }
  if (method === "GET") return;
  if (scope === "read") {
    throw new ScopeError(`This agent token is read-only; ${method} ${path} needs the "pr" or "full" scope.`);
  }
  if (scope === "pr") {
    if (method === "POST" && prWriteAllowed(path)) return;
    throw new ScopeError(`This agent token has "pr" scope (open branches/commits/PRs/issues/comments only); ${method} ${path} is not allowed. Mint a "full"-scope token for merges or repo settings.`);
  }
  // scope === "full": anything else inside the bound repo, short of alwaysDenied above.
}

/** Returns a client with the same {get,post,put,patch,del,raw} shape as rithubApi.mjs's makeClient, but scope-checked. */
export function wrapClient(api, binding) {
  // Every method is `async` on purpose, even though checkScope itself is
  // synchronous: it turns a scope violation into a rejected promise
  // instead of a synchronous throw, so callers can always `await` or
  // `.catch()` uniformly regardless of which branch (scope check vs. the
  // real HTTP call) produced the error.
  return {
    async get(path, opts) {
      checkScope(binding, "GET", path);
      return api.get(path, opts);
    },
    async post(path, json, opts) {
      checkScope(binding, "POST", path);
      return api.post(path, json, opts);
    },
    async put(path, json, opts) {
      checkScope(binding, "PUT", path);
      return api.put(path, json, opts);
    },
    async patch(path, json, opts) {
      checkScope(binding, "PATCH", path);
      return api.patch(path, json, opts);
    },
    async del(path, opts) {
      checkScope(binding, "DELETE", path);
      return api.del(path, opts);
    },
    async raw(path, opts) {
      checkScope(binding, "GET", path);
      return api.raw(path, opts);
    },
  };
}
