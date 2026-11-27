// Agent signup, no human: an AI agent gets a real Rithub account, a scoped
// access token and a first repo from one unauthenticated HTTP call --
// the same "temporary-first, claim later by email" shape as
// `npx scribase init --temp` (edge-repos/scribase-cli/src/cli/init.ts).
//
// Why this lives in rithub-mcp (not apps/console/lib/gitea.ts): that file's
// `provision()` is reached only from a signed-in Console session (an
// existing human account); this is the opposite case -- no session, no
// account yet. rithub-mcp is already the one service deployed at
// rithub.dev/mcp with a direct line to the Rithub REST API, so the new
// routes (agentSignup.mjs + the /agent-signup* handlers in http.mjs) sit
// next to it rather than adding a second credentialed service.
//
// Unlike every other file in this package, this one DOES hold a
// credential of its own: RITHUB_ADMIN_TOKEN (a Rithub admin PAT). Routes
// built on it answer 503 "not configured" until that env var is set --
// same fail-closed shape as apps/console/lib/deps.ts's `gitea: null`.
//
// Abuse resistance (single Node process on railyard-box, not an edge
// Worker, so in-memory state is fine -- see the per-process caveat on
// RATE_LIMIT below): a short proof-of-work challenge instead of a CAPTCHA
// (an agent cannot solve a CAPTCHA; it can burn a few hundred ms of CPU),
// plus a small per-account repo quota via Rithub's own `max_repo_creation`
// admin field, lifted on claim.

import { randomBytes, createHash } from "node:crypto";
import { mkdirSync, appendFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { makeClient, ApiError } from "./rithubApi.mjs";

const DATA_DIR = process.env.RITHUB_MCP_DATA_DIR || join(dirname(dirname(fileURLToPath(import.meta.url))), "data");
const SIGNUP_LOG_PATH = join(DATA_DIR, "agent-signups.jsonl");

export const PLACEHOLDER_EMAIL_SUFFIX = "@agents.rithub.dev";
// `baseUrl` elsewhere in this module is the *internal* admin-API base
// (RITHUB_BASE_URL, http://127.0.0.1:3350 on railyard-box -- set that way
// deliberately so admin calls skip Cloudflare's ~100s edge timeout on a
// slow migrate). It must never leak into a URL handed back to an agent --
// confirmed live, 2026-11-26: the git_remote this returned was
// `https://127.0.0.1:3350/...`, unreachable and TLS-invalid from outside
// the box. Everything returned to the caller uses this public host instead.
const PUBLIC_BASE_URL = process.env.RITHUB_PUBLIC_BASE_URL || "https://rithub.dev";
const DEFAULT_REPO_NAME = "first-repo";
const DEFAULT_BITS = 18; // ~2^18 sha256 hashes, well under a second on any laptop or CI runner
const CHALLENGE_TTL_MS = 5 * 60 * 1000;
const MAX_USERNAME_ATTEMPTS = 5;
/** Repos an unclaimed agent account may create (SB4-style small quota, Rithub's own `max_repo_creation` admin field). */
const UNCLAIMED_REPO_QUOTA = 3;
/** What `max_repo_creation` is set to once a human claims the account (Rithub's "no cap" sentinel is -1). */
const CLAIMED_REPO_QUOTA = -1;

export class SignupError extends Error {
  constructor(status, message) {
    super(message);
    this.status = status;
  }
}

// ---- Proof-of-work (mirrors edge-repos/scribase-cli/src/cli/pow.ts's
// shape: sha256(challenge + ":" + nonce) needs `bits` leading zero bits) ----

const challenges = new Map(); // challenge -> { bits, expiresAt }

function pruneChallenges(now = Date.now()) {
  for (const [key, value] of challenges) if (value.expiresAt <= now) challenges.delete(key);
}

export function issueChallenge(bits = DEFAULT_BITS) {
  pruneChallenges();
  const challenge = randomBytes(18).toString("hex");
  challenges.set(challenge, { bits, expiresAt: Date.now() + CHALLENGE_TTL_MS });
  return { challenge, bits };
}

function leadingZeroBits(buf) {
  let bits = 0;
  for (const byte of buf) {
    if (byte === 0) {
      bits += 8;
      continue;
    }
    let b = byte;
    while ((b & 0x80) === 0) {
      bits += 1;
      b <<= 1;
    }
    break;
  }
  return bits;
}

/** Consumes a challenge (single use -- deleted whether it passes or fails) and checks the solution. */
export function verifyChallenge(challenge, nonce) {
  pruneChallenges();
  const record = challenges.get(challenge);
  challenges.delete(challenge);
  if (!record) return { ok: false, reason: "challenge is unknown, expired, or already used" };
  if (typeof nonce !== "string" || nonce.length === 0 || nonce.length > 64) {
    return { ok: false, reason: "nonce must be a short string" };
  }
  const hash = createHash("sha256").update(`${challenge}:${nonce}`).digest();
  if (leadingZeroBits(hash) < record.bits) return { ok: false, reason: "proof-of-work does not meet the required difficulty" };
  return { ok: true };
}

// ---- Per-IP rate limit. In-memory: resets on a restart and is per
// process, which is the right floor for one Node process on one box, not
// for a multi-region edge deployment -- call this out in plans/railyard.md
// rather than pretend it is stronger than it is. ----

const signupsByIp = new Map(); // ip -> timestamps[]

export function checkRateLimit(ip, { maxPerHour = Number(process.env.AGENT_SIGNUP_MAX_PER_IP_HOUR || 5), now = Date.now() } = {}) {
  const cutoff = now - 60 * 60 * 1000;
  const key = ip || "unknown";
  const existing = (signupsByIp.get(key) || []).filter((t) => t > cutoff);
  if (existing.length >= maxPerHour) return false;
  existing.push(now);
  signupsByIp.set(key, existing);
  return true;
}

// ---- Rithub admin calls. `admin` is a client built by the caller
// (http.mjs, from RITHUB_ADMIN_TOKEN) via makeClient(), the same injection
// style as agentTokenActions.mjs takes `api` -- so these two functions
// never read an env var themselves and a test can pass a fake admin. ----

function randomAgentUsername() {
  return `agent-${randomBytes(6).toString("base64url").replace(/[^a-z0-9]/gi, "").toLowerCase().slice(0, 10) || randomBytes(5).toString("hex")}`;
}

function randomPassword() {
  // Never returned to any caller. Held only in this function's scope long
  // enough to Basic-auth the one token-mint call below, then discarded.
  return `${randomBytes(24).toString("base64url")}Aa1!`;
}

function logSignup(entry) {
  try {
    mkdirSync(DATA_DIR, { recursive: true });
    appendFileSync(SIGNUP_LOG_PATH, `${JSON.stringify({ at: new Date().toISOString(), ...entry })}\n`);
  } catch {
    // An audit-log write failure must never fail the signup itself.
  }
}

async function createAgentUser(admin) {
  for (let attempt = 0; attempt < MAX_USERNAME_ATTEMPTS; attempt++) {
    const username = randomAgentUsername();
    // Derived from the (random, per-attempt) username, not a fixed
    // string: Rithub enforces unique emails at creation time too, so a
    // constant placeholder would 422 on every signup after the first.
    const email = `${username}${PLACEHOLDER_EMAIL_SUFFIX}`;
    const password = randomPassword();
    try {
      // login_name is required by this Rithub install's admin-create-user
      // validation even though the API docs mark it optional (confirmed
      // live, 2026-11-26: omitting it 500s with "[LoginName]: Required").
      // Setting it to the username matches the normal local-account shape.
      await admin.post("/admin/users", { username, email, password, login_name: username, must_change_password: false });
      return { username, password };
    } catch (err) {
      if (err instanceof ApiError && err.status === 422) continue; // username or email taken: retry with a fresh one
      throw err;
    }
  }
  throw new SignupError(503, "could not allocate a free agent username after several attempts");
}

async function mintTokenForUser({ baseUrl, username, password, scopes, name }) {
  const url = `${baseUrl.replace(/\/$/, "")}/api/v1/users/${encodeURIComponent(username)}/tokens`;
  // Rithub (the engine behind it) requires HTTP Basic auth for this one
  // endpoint even for a site admin -- a token can never mint another
  // token for someone else, which is why admin-token+sudo (used for every
  // other call here) does not work for this step.
  const basic = Buffer.from(`${username}:${password}`, "utf8").toString("base64");
  const res = await fetch(url, {
    method: "POST",
    headers: { "content-type": "application/json", authorization: `Basic ${basic}` },
    body: JSON.stringify({ name, scopes }),
  });
  const text = await res.text();
  let body = null;
  try {
    body = text ? JSON.parse(text) : null;
  } catch {
    body = null;
  }
  if (res.status !== 201 || !body?.sha1) {
    throw new SignupError(502, `could not mint an access token for the new account (HTTP ${res.status})`);
  }
  return body.sha1;
}

/**
 * Creates a fresh `agent-*` Rithub account, a repo-scoped access token and
 * one starter repo. No session, no email verification, no human in the
 * loop. Returns the git remote with the token embedded (`https://<token>@
 * host/<owner>/<repo>.git`) so `git push` works with no further setup.
 */
export async function provisionAgent({ admin, baseUrl, repoName = DEFAULT_REPO_NAME, ip } = {}) {
  if (!admin) throw new SignupError(503, "agent signup is not configured yet (RITHUB_ADMIN_TOKEN is unset)");
  const safeRepoName = /^[a-zA-Z0-9._-]{1,100}$/.test(repoName) ? repoName : DEFAULT_REPO_NAME;

  const { username, password } = await createAgentUser(admin);
  // login_name is required on this Rithub install's admin edit-user
  // validation too (confirmed live, 2026-11-26: omitting it 500s with
  // the same "[LoginName]: Required" as the create-user call above).
  await admin.patch(`/admin/users/${encodeURIComponent(username)}`, { login_name: username, max_repo_creation: UNCLAIMED_REPO_QUOTA });

  // auto_init:false -- dogfooded live 2026-11-28: with auto_init:true the
  // starter repo already has a server-authored "Initial commit" (a README)
  // on `main`, so the exact "git add -A && git commit && git push -u origin
  // main" we print below always hits a non-fast-forward rejection (unrelated
  // histories) -- a 100%-repro activation blocker for every agent-signup
  // caller, not an edge case. An empty repo accepts the agent's first push
  // as a clean new branch (verified live against this same API).
  const repo = await admin.post(`/admin/users/${encodeURIComponent(username)}/repos`, {
    name: safeRepoName,
    auto_init: false,
    default_branch: "main",
  });

  const token = await mintTokenForUser({
    baseUrl,
    username,
    password,
    scopes: ["write:repository", "read:user"],
    name: "agent-signup",
  });

  const host = new URL(PUBLIC_BASE_URL).host;
  const gitRemote = `https://${encodeURIComponent(username)}:${token}@${host}/${username}/${safeRepoName}.git`;

  logSignup({ event: "signup", username, repo: `${username}/${safeRepoName}`, ip });

  return {
    username,
    token,
    scopes: ["write:repository", "read:user"],
    repo: `${username}/${safeRepoName}`,
    html_url: repo.html_url,
    clone_url: repo.clone_url,
    git_remote: gitRemote,
    quota: { repos: UNCLAIMED_REPO_QUOTA },
    claim: "unclaimed until a human calls POST /agent-signup/claim with this token and a real email",
  };
}

/**
 * A human claims an agent-provisioned account: presents the token it was
 * given (proof of control -- the same bearer-capability model as the
 * token itself) plus their real email. Sets that email (so Rithub's own
 * "forgot password" mail, at /user/forgot_password, can hand the human a
 * real password for this account) and lifts the repo quota. No new
 * infrastructure: reuses Rithub's own admin fields and mailer.
 */
export async function claimAgent({ admin, baseUrl, token, email, ip }) {
  if (!admin) throw new SignupError(503, "agent signup is not configured yet (RITHUB_ADMIN_TOKEN is unset)");
  if (!token) throw new SignupError(401, "token is required");
  if (typeof email !== "string" || !/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(email)) throw new SignupError(400, "email must look like an email address");

  const asUser = makeClient({ baseUrl, token });
  let profile;
  try {
    profile = await asUser.get("/user");
  } catch (err) {
    if (err instanceof ApiError && (err.status === 401 || err.status === 403)) {
      throw new SignupError(401, "token is invalid, revoked, or not a Rithub access token");
    }
    throw err;
  }
  if (!profile.login || !profile.login.startsWith("agent-")) {
    throw new SignupError(403, "this token does not belong to an agent-signup account");
  }
  if (!profile.email || !profile.email.endsWith(PLACEHOLDER_EMAIL_SUFFIX)) {
    throw new SignupError(409, "this account was already claimed");
  }

  await admin.patch(`/admin/users/${encodeURIComponent(profile.login)}`, {
    login_name: profile.login,
    email,
    max_repo_creation: CLAIMED_REPO_QUOTA,
  });

  logSignup({ event: "claim", username: profile.login, email, ip });

  return {
    username: profile.login,
    email,
    quota: "removed",
    next: "open https://rithub.dev/user/forgot_password, enter this email, and set a real password to sign in as this account",
  };
}
