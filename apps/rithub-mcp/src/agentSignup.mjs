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
import { isDisposableDomain, hasQaBypass } from "./disposableEmail.mjs";
import { sendSignupCode } from "./mailer.mjs";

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

// ---- Per-email-domain rate limit, same shape as checkRateLimit above but
// keyed by the signup email's domain instead of the caller's IP -- catches
// one domain (a disposable one that slipped past the deny-list, or one
// company's own mail server) being used for a burst of accounts behind
// many different IPs, which the per-IP limit alone would miss. ----

const signupsByDomain = new Map(); // domain -> timestamps[]

export function checkDomainRateLimit(domain, { maxPerHour = Number(process.env.AGENT_SIGNUP_MAX_PER_DOMAIN_HOUR || 10), now = Date.now() } = {}) {
  const cutoff = now - 60 * 60 * 1000;
  const key = domain || "unknown";
  const existing = (signupsByDomain.get(key) || []).filter((t) => t > cutoff);
  if (existing.length >= maxPerHour) return false;
  existing.push(now);
  signupsByDomain.set(key, existing);
  return true;
}

// ---- Email-verified signup (`rit signup --email`/`--verify`): a short
// numeric one-time code, mailed via mailer.mjs, instead of the
// proof-of-work challenge above -- for a caller that has a real mailbox
// and wants the account bound to it from the start (no later `claim`
// step). Same in-memory/per-process caveat as the PoW challenge map. ----

const emailCodes = new Map(); // normalized email -> { codeHash, expiresAt, attempts }
const EMAIL_CODE_TTL_MS = 10 * 60 * 1000;
const MAX_CODE_ATTEMPTS = 5;

function normalizeEmail(email) {
  return String(email || "").trim().toLowerCase();
}

function hashCode(code) {
  return createHash("sha256").update(code).digest("hex");
}

function randomCode() {
  // 6 digits, zero-padded -- easy to type back from a phone's mail app.
  return String(randomBytes(4).readUInt32BE(0) % 1_000_000).padStart(6, "0");
}

/**
 * `POST /agent-signup/email/start`: validates + rate-limits the address,
 * mails a fresh one-time code, and returns once the mail is accepted by
 * the SMTP server (not once it's delivered -- same "accepted" semantics
 * every other mail-sending script in this codebase uses).
 */
export async function startEmailSignup({ email, ip, qaBypassHeader, now = Date.now(), mailer = sendSignupCode } = {}) {
  const normalized = normalizeEmail(email);
  if (!/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(normalized)) throw new SignupError(400, "email must look like an email address");
  if (isDisposableDomain(normalized) && !hasQaBypass(qaBypassHeader)) {
    throw new SignupError(422, "that email domain is a disposable/temp-mail provider -- use `rit signup` (no --email) instead, or a real mailbox");
  }
  if (!checkRateLimit(ip, { now })) throw new SignupError(429, "too many signups from this address in the last hour; try again later");
  if (!checkDomainRateLimit(emailDomainOf(normalized), { now })) throw new SignupError(429, "too many signups for this email's domain in the last hour; try again later");

  const code = randomCode();
  emailCodes.set(normalized, { codeHash: hashCode(code), expiresAt: now + EMAIL_CODE_TTL_MS, attempts: 0 });
  const sent = await mailer({ to: normalized, code }).catch((err) => {
    throw new SignupError(502, `could not send the verification email: ${err.message}`);
  });
  if (!sent) throw new SignupError(502, "could not send the verification email");
  logSignup({ event: "email_start", email: normalized, ip });
  return { email: normalized, expires_in_seconds: Math.round(EMAIL_CODE_TTL_MS / 1000) };
}

function emailDomainOf(email) {
  return email.split("@")[1] || "";
}

/** Consumes a code (single use on success; counts failed attempts against the same TTL window otherwise) -- mirrors verifyChallenge's single-use shape above. */
function verifyEmailCode(email, code) {
  const normalized = normalizeEmail(email);
  const record = emailCodes.get(normalized);
  if (!record || record.expiresAt <= Date.now()) {
    emailCodes.delete(normalized);
    return { ok: false, reason: "no pending code for this email (it may have expired after 10 minutes) -- run `rit signup --email` again" };
  }
  if (record.attempts >= MAX_CODE_ATTEMPTS) {
    emailCodes.delete(normalized);
    return { ok: false, reason: "too many wrong codes -- run `rit signup --email` again for a fresh one" };
  }
  if (typeof code !== "string" || hashCode(code) !== record.codeHash) {
    record.attempts += 1;
    return { ok: false, reason: "that code is wrong or expired" };
  }
  emailCodes.delete(normalized);
  return { ok: true };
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

/** A username slug from an email's local part (`a.name+tag@x.com` -> `a-name`), for the email-verified path -- nicer than a random `agent-xxxxx` handle when a real human picked the email. Falls back to a random suffix on a collision. */
function usernameFromEmail(email, attempt) {
  const local = email.split("@")[0].replace(/\+.*$/, "");
  const slug = local.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "").slice(0, 30) || "user";
  return attempt === 0 ? slug : `${slug}-${randomBytes(3).toString("hex")}`;
}

/** Creates a fresh Rithub user. `email` omitted -> an `agent-*` login with a placeholder `@agents.rithub.dev` address (the zero-human PoW path). `email` given -> a slug login derived from it, with the real address set at creation (the email-verified path -- no later `claim` needed). */
async function createAgentUser(admin, email) {
  for (let attempt = 0; attempt < MAX_USERNAME_ATTEMPTS; attempt++) {
    const username = email ? usernameFromEmail(email, attempt) : randomAgentUsername();
    // Derived from the (random, per-attempt) username when there's no
    // real email, not a fixed string: Rithub enforces unique emails at
    // creation time too, so a constant placeholder would 422 on every
    // signup after the first.
    const accountEmail = email || `${username}${PLACEHOLDER_EMAIL_SUFFIX}`;
    const password = randomPassword();
    try {
      // login_name is required by this Rithub install's admin-create-user
      // validation even though the API docs mark it optional (confirmed
      // live, 2026-11-26: omitting it 500s with "[LoginName]: Required").
      // Setting it to the username matches the normal local-account shape.
      await admin.post("/admin/users", { username, email: accountEmail, password, login_name: username, must_change_password: false });
      return { username, password };
    } catch (err) {
      if (err instanceof ApiError && err.status === 422) continue; // username or email taken: retry with a fresh one
      throw err;
    }
  }
  throw new SignupError(503, "could not allocate a free username after several attempts");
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

/** Shared by `provisionAgent` (no email) and `provisionAgentWithEmail` (email-verified) below -- same account+repo+token shape either way, differing only in what's passed to `createAgentUser` and which quota/claim note comes back. */
async function provisionAccount({ admin, baseUrl, repoName, email, quota, claimNote, logEvent, ip }) {
  if (!admin) throw new SignupError(503, "agent signup is not configured yet (RITHUB_ADMIN_TOKEN is unset)");
  const safeRepoName = /^[a-zA-Z0-9._-]{1,100}$/.test(repoName) ? repoName : DEFAULT_REPO_NAME;

  const { username, password } = await createAgentUser(admin, email);
  // login_name is required on this Rithub install's admin edit-user
  // validation too (confirmed live, 2026-11-26: omitting it 500s with
  // the same "[LoginName]: Required" as the create-user call above).
  await admin.patch(`/admin/users/${encodeURIComponent(username)}`, { login_name: username, max_repo_creation: quota });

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
    scopes: ["write:repository", "read:user", "read:issue", "write:issue"],
    name: "agent-signup",
  });

  const host = new URL(PUBLIC_BASE_URL).host;
  const gitRemote = `https://${encodeURIComponent(username)}:${token}@${host}/${username}/${safeRepoName}.git`;

  logSignup({ event: logEvent, username, email, repo: `${username}/${safeRepoName}`, ip });

  return {
    username,
    ...(email ? { email } : {}),
    token,
    scopes: ["write:repository", "read:user", "read:issue", "write:issue"],
    repo: `${username}/${safeRepoName}`,
    html_url: repo.html_url,
    clone_url: repo.clone_url,
    git_remote: gitRemote,
    quota: { repos: quota },
    claim: claimNote,
  };
}

/**
 * Creates a fresh `agent-*` Rithub account, a repo-scoped access token and
 * one starter repo. No session, no email verification, no human in the
 * loop. Returns the git remote with the token embedded (`https://<token>@
 * host/<owner>/<repo>.git`) so `git push` works with no further setup.
 */
export async function provisionAgent({ admin, baseUrl, repoName = DEFAULT_REPO_NAME, ip } = {}) {
  return provisionAccount({
    admin,
    baseUrl,
    repoName,
    quota: UNCLAIMED_REPO_QUOTA,
    claimNote: "unclaimed until a human calls POST /agent-signup/claim with this token and a real email",
    logEvent: "signup",
    ip,
  });
}

/**
 * `rit signup --email`/`--verify`'s account-creation step, called only
 * after `verifyEmailCode` above has confirmed the caller controls `email`.
 * Unlike `provisionAgent`, the real email is set at creation (no
 * `agents.rithub.dev` placeholder) and the repo quota is lifted
 * immediately -- proving a real mailbox already does what `claimAgent`
 * otherwise exists to do, so there is no separate claim step on this path.
 */
export async function provisionAgentWithEmail({ admin, baseUrl, repoName = DEFAULT_REPO_NAME, email, ip }) {
  return provisionAccount({
    admin,
    baseUrl,
    repoName,
    email,
    quota: CLAIMED_REPO_QUOTA,
    claimNote: "already claimed -- this account's email was verified at signup",
    logEvent: "email_signup",
    ip,
  });
}

/**
 * A human claims an agent-provisioned account: presents the token it was
 * given (proof of control -- the same bearer-capability model as the
 * token itself) plus their real email. Sets that email (so Rithub's own
 * "forgot password" mail, at /user/forgot_password, can hand the human a
 * real password for this account) and lifts the repo quota. No new
 * infrastructure: reuses Rithub's own admin fields and mailer.
 */
/** `POST /agent-signup/email/verify`: checks the code, then provisions the account. Kept as one call (not two exports) so http.mjs can't accidentally provision without a verified code. */
export async function completeEmailSignup({ admin, baseUrl, email, code, repoName, ip }) {
  const check = verifyEmailCode(email, code);
  if (!check.ok) throw new SignupError(400, check.reason);
  return provisionAgentWithEmail({ admin, baseUrl, repoName, email: normalizeEmail(email), ip });
}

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
