#!/usr/bin/env node
// RIT-ACT gap 1 -- server-side enforcement (2026-12-01). Sits in front of
// ONLY the one real git-smart-HTTP write path, `POST /{owner}/{repo}(.git)/
// git-receive-pack` (Caddy `handle` block, matched before the engine's own
// catch-all reverse_proxy -- every other path, including clone/fetch and
// the web UI, never reaches this process at all). Everything not needing
// inspection is a pure byte-for-byte reverse proxy to the real engine
// (127.0.0.1:3350) -- zero behavior change for a human token, and for an
// agent-session token doing an ordinary push to a non-protected branch.
//
// What this closes: today a raw `git push`/`git push --force`/branch
// delete made with an agent-session token completely bypasses `rit
// push`'s own client-side hold logic (packages/rithub-cli/src/
// push-approval.mjs) -- the server never saw a reason to stop it. This
// service is the `pre-receive`-equivalent hold point the architecture doc
// calls for (plans/rithub-docs/architecture/00-overview.md §3/§4,
// "push-approval hold mechanism": drive a hold check for agent-token
// pushes only, human pushes exit immediately, no behavior change) --
// implemented as a thin HTTP reverse proxy rather than the engine's own
// Go-binary `pre-receive` hook, since that hook has no way to see which
// HTTP credential authenticated a given push (the engine's hook env only
// ever carries the signed-in *user*, never *which of their tokens*); a
// proxy sitting in front of the git-http routes is the one place in this
// stack that still has the raw Authorization header.
//
// Decision for what gets held, same semantics as `rit push`'s own
// protectedBranches check (push-approval.mjs): a push whose target is a
// DELETE, or whose target ref is a protected branch (the repo's own
// default branch, or main/master, or RITHUB_PROTECTED_BRANCHES) is held
// -- regardless of whether the client happened to pass `--force` (the
// wire protocol carries no such flag to inspect; protected-branch-or-
// delete is the real, closeable half of the gap -- see README "Known
// boundary").
import http from "node:http";
import { tryParseReceivePackHeader, encodePktLine, FLUSH_PKT, isAllZero, buildReceivePackResult } from "../src/pktLine.mjs";
import { agentMarkFor } from "../src/agentLedger.mjs";
import { createPendingApproval, confirmPendingPush } from "../src/approvalsClient.mjs";
import { repoDefaultBranch, protectedBranches } from "../src/ritInfo.mjs";
import { recordPushAndCheckCap, DEFAULT_CAP_PER_HOUR } from "../src/pushCapLedger.mjs";
import { recordDailyPushAndCheckCap } from "../src/dailyPushCapLedger.mjs";
import { getPlanStatus } from "../src/entitlementStatus.mjs";
import { scanPushForSecretDocs } from "../src/agentDocScanner.mjs";
import { notifyPresetCheck } from "../src/presetNotify.mjs";
import { recordAndCheckCollision } from "../src/collisionDetector.mjs";
import { recordSessionPush, getCostTable } from "../src/sessionCostLedger.mjs";

const PORT = Number(process.env.PORT || 3363);
const UPSTREAM_HOST = process.env.RITHUB_UPSTREAM_HOST || "127.0.0.1";
const UPSTREAM_PORT = Number(process.env.RITHUB_UPSTREAM_PORT || 3350);
const RITHUB_BASE_URL = (process.env.RITHUB_BASE_URL || "https://rithub.dev").replace(/\/+$/, "");

const RECEIVE_PACK_RE = /^\/([^/]+)\/([^/]+?)(\.git)?\/git-receive-pack$/;

function extractToken(authHeader) {
  if (!authHeader) return null;
  let m = /^(?:token|bearer)\s+(.+)$/i.exec(authHeader);
  if (m) return m[1].trim();
  m = /^Basic\s+(.+)$/i.exec(authHeader);
  if (!m) return null;
  try {
    const decoded = Buffer.from(m[1], "base64").toString("utf8");
    const idx = decoded.indexOf(":");
    return idx === -1 ? decoded : decoded.slice(idx + 1);
  } catch {
    return null;
  }
}

/** Headers safe to forward as-is to a request this process is about to
 * rewrite the framing of. `content-length`/`transfer-encoding` are
 * dropped on purpose: Node's http.IncomingMessage already hands us
 * de-chunked bytes regardless of how the client framed them, and we may
 * be writing a different total length than the original (rewritten ref
 * line) or an unknown-ahead-of-time length (plain pipe) -- in both cases
 * the safe move is to let Node's own http client choose the outbound
 * framing (chunked, since we never set Content-Length here) rather than
 * copy a framing header that would then describe the wrong thing. */
function forwardableHeaders(headers) {
  const copy = { ...headers };
  delete copy["content-length"];
  delete copy["transfer-encoding"];
  delete copy["host"];
  return copy;
}

/** Pure byte-for-byte reverse proxy to the real engine. `prefix`, if
 * given, is bytes already pulled off `req` (while peeking for a ref-
 * update header) that must be replayed before the live stream continues. */
function passthrough(req, res, { prefix } = {}) {
  const upstreamReq = http.request(
    { host: UPSTREAM_HOST, port: UPSTREAM_PORT, method: req.method, path: req.url, headers: forwardableHeaders(req.headers) },
    (upstreamRes) => {
      res.writeHead(upstreamRes.statusCode, forwardableHeaders(upstreamRes.headers));
      upstreamRes.pipe(res);
    }
  );
  upstreamReq.on("error", (err) => {
    if (!res.headersSent) res.writeHead(502, { "content-type": "text/plain" });
    res.end(`agent-gateway: upstream error: ${err.message}`);
  });
  if (prefix && prefix.length) upstreamReq.write(prefix);
  req.pipe(upstreamReq);
}

/** Reads `req` until a complete ref-update header (ending in the flush
 * pkt) has been seen, then pauses the stream. Resolves `{ commands,
 * headerLength, buf }` -- `buf` is everything read so far (header +
 * whatever of the packfile happened to arrive in the same chunk(s)),
 * `buf.subarray(headerLength)` is that already-read packfile prefix. */
function bufferReceivePackHeader(req) {
  return new Promise((resolve, reject) => {
    let buf = Buffer.alloc(0);
    const onData = (chunk) => {
      buf = Buffer.concat([buf, chunk]);
      let parsed;
      try {
        parsed = tryParseReceivePackHeader(buf);
      } catch (err) {
        cleanup();
        reject(err);
        return;
      }
      if (parsed) {
        cleanup();
        req.pause();
        resolve({ ...parsed, buf });
      }
    };
    const onEnd = () => {
      cleanup();
      reject(new Error("request ended before a complete ref-update header was seen"));
    };
    const onError = (err) => {
      cleanup();
      reject(err);
    };
    function cleanup() {
      req.off("data", onData);
      req.off("end", onEnd);
      req.off("error", onError);
    }
    req.on("data", onData);
    req.on("end", onEnd);
    req.on("error", onError);
  });
}

function drainAndDiscard(req) {
  req.resume();
  req.on("data", () => {});
}

/** RIT-LEG: reads `req` fully to end (past whatever `bufferReceivePackHeader`
 * already consumed, passed in as `prefix`), so agentDocScanner.mjs can parse
 * the complete packfile before anything is forwarded. Same pause-then-resolve
 * shape as `bufferReceivePackHeader`, with one addition: a size cap. A push
 * over `maxBytes` stops buffering immediately (whatever was collected is
 * handed back as `collected`, and `req` is paused, exactly like the header
 * buffer is, so the caller's own `passthrough(req, res, { prefix })` can
 * safely resume it) -- this never blocks or holds a push for being big, it
 * just skips the content scan for that one push and says so in the log
 * (documented boundary, same "fails open on an operational limit, fails
 * closed on an actual finding" split pushCapLedger.mjs already uses). */
function bufferFullBody(req, prefix, { maxBytes = 150 * 1024 * 1024 } = {}) {
  return new Promise((resolve, reject) => {
    let total = prefix.length;
    const chunks = [prefix];
    // `req` arrives here already PAUSED -- `bufferReceivePackHeader` calls
    // `req.pause()` right before resolving. Attaching a 'data' listener
    // alone does NOT put a paused stream back into flowing mode (only
    // `.pipe()`/`.resume()` do that), so without this call every byte
    // after the header would sit unread forever and this promise would
    // never settle (the real bug behind the first live test of this file:
    // a push hung until Cloudflare's own 524 origin-timeout killed it,
    // nothing landed -- see plans/railyard.md RIT-LEG entry).
    req.resume();
    const onData = (chunk) => {
      total += chunk.length;
      chunks.push(chunk);
      if (total > maxBytes) {
        cleanup();
        req.pause();
        resolve({ tooLarge: true, collected: Buffer.concat(chunks) });
      }
    };
    const onEnd = () => {
      cleanup();
      resolve({ tooLarge: false, full: Buffer.concat(chunks) });
    };
    const onError = (err) => {
      cleanup();
      reject(err);
    };
    function cleanup() {
      req.off("data", onData);
      req.off("end", onEnd);
      req.off("error", onError);
    }
    req.on("data", onData);
    req.on("end", onEnd);
    req.on("error", onError);
  });
}

/** Same upstream-forwarding shape as `passthrough()`, for the one case where
 * `req` has already been fully drained into memory (by `bufferFullBody`, so
 * agentDocScanner.mjs could inspect it) and can no longer be `.pipe()`d --
 * writes the already-buffered bytes instead of streaming `req` live. */
function forwardBuffered(req, res, { headerBytes, packBuffer }) {
  const upstreamReq = http.request(
    { host: UPSTREAM_HOST, port: UPSTREAM_PORT, method: req.method, path: req.url, headers: forwardableHeaders(req.headers) },
    (upstreamRes) => {
      res.writeHead(upstreamRes.statusCode, forwardableHeaders(upstreamRes.headers));
      upstreamRes.pipe(res);
    }
  );
  upstreamReq.on("error", (err) => {
    if (!res.headersSent) res.writeHead(502, { "content-type": "text/plain" });
    res.end(`agent-gateway: upstream error: ${err.message}`);
  });
  upstreamReq.write(headerBytes);
  upstreamReq.end(packBuffer);
}

function sendReceivePackResult(res, { refResults, sideband }) {
  const body = buildReceivePackResult({ refResults, sideband });
  res.writeHead(200, { "content-type": "application/x-git-receive-pack-result", "content-length": String(body.length) });
  res.end(body);
}

function hasSideband(caps) {
  return /\bside-band-64k\b/.test(caps || "");
}

async function handleReceivePack(req, res, owner, repo) {
  const token = extractToken(req.headers.authorization);
  const mark = token ? agentMarkFor(token) : null;
  if (!mark) {
    // No agent-session attribution for this token (unmarked = treated as
    // human, the safe default) -- zero behavior change, pure pipe.
    passthrough(req, res);
    return;
  }

  let header;
  try {
    header = await bufferReceivePackHeader(req);
  } catch (err) {
    console.error(`agent-gateway: could not read ref-update header for ${owner}/${repo}:`, err.message);
    res.writeHead(400, { "content-type": "text/plain" });
    res.end(`agent-gateway: ${err.message}`);
    return;
  }
  const { commands, headerLength, buf } = header;
  if (commands.length === 0) {
    passthrough(req, res, { prefix: buf });
    return;
  }

  if (mark.revoked) {
    // One-click "Revoke" from the token-settings panel (apps/rithub-server's
    // applications.tmpl override, via apps/rithub-approvals's
    // `revokeMarkForLogin`) -- a revoked agent token can never push
    // anything through this gateway again, not just protected branches.
    // No hold is registered (there's nothing a human needs to approve
    // into existence): every ref update in this push is rejected outright.
    drainAndDiscard(req);
    sendReceivePackResult(res, {
      sideband: hasSideband(commands[0]?.caps),
      refResults: commands.map((c) => ({ ref: c.ref, ok: false, message: "agent-gateway: this agent token was revoked, sign in again" })),
    });
    return;
  }

  // RIT-ANA: per-agent cost/cap chargeback (plans/railyard.md IDEAS
  // 2026-12-04 idea 8). Recorded for every real push attempt by an
  // agent-marked token, regardless of what happens to it next (allow,
  // hold, block) -- see sessionCostLedger.mjs's own comment on why.
  recordSessionPush({ owner, repo, sessionId: mark.sessionId, login: mark.login });

  const defaultBranch = await repoDefaultBranch({ owner, repo, token });
  const protectedSet = protectedBranches(defaultBranch);
  const decided = commands.map((cmd) => {
    // Scoped to branch refs only, same as `rit branch delete`/`rit push`
    // (neither ever touches a tag) -- a tag delete/push is never held by
    // this pass, it's simply out of scope, not silently widened.
    const isBranchRef = cmd.ref.startsWith("refs/heads/");
    const isDelete = isAllZero(cmd.newrev);
    const branchName = isBranchRef ? cmd.ref.replace(/^refs\/heads\//, "") : null;
    const needsHold = isBranchRef && (isDelete || protectedSet.has(branchName));
    return { ...cmd, isBranchRef, isDelete, branchName, needsHold };
  });

  const anyNeedsHold = decided.some((c) => c.needsHold);

  // RIT-LEG: AGENTS.md/CLAUDE.md/.mcp.json secret scan (agentDocScanner.mjs).
  // Scoped to the same one-ref-at-a-time, branch-only, non-delete shape the
  // cap/hold logic below already uses -- a delete can't introduce new
  // content, and a multi-ref push is already rejected outright a few lines
  // down. Scanning needs the COMPLETE packfile (the cap/hold logic never
  // did -- see bin/start.mjs's original header comment: "the packfile
  // itself is never parsed"), so for exactly this one shape the rest of
  // this function forwards from a fully-buffered `packBuffer` instead of
  // piping `req` live; every other shape below is untouched and still
  // streams exactly as it did before this scanner existed.
  const singleBranchPush = decided.length === 1 && decided[0].isBranchRef && !decided[0].isDelete;
  let packBuffer = null;
  let scanHold = null;
  if (singleBranchPush) {
    const bodyResult = await bufferFullBody(req, buf.subarray(headerLength));
    if (bodyResult.tooLarge) {
      console.warn(`agent-gateway: push to ${owner}/${repo} exceeds the doc-scanner size cap, skipping content scan for this push only`);
      passthrough(req, res, { prefix: Buffer.concat([buf.subarray(0, headerLength), bodyResult.collected]) });
      return;
    }
    packBuffer = bodyResult.full;
    const scan = await scanPushForSecretDocs({ owner, repo, branch: decided[0].branchName, token, newrev: decided[0].newrev, packBuffer });
    if (scan.decision === "block") {
      sendReceivePackResult(res, {
        sideband: hasSideband(commands[0]?.caps),
        refResults: [{ ref: decided[0].ref, ok: false, message: scan.message }],
      });
      return;
    }
    if (scan.decision === "hold") scanHold = scan.reason;

    // RIT-ACT: merge-collision detector for parallel agent sessions
    // (plans/railyard.md IDEAS 2026-12-04 idea 7). Only meaningful once
    // we know this push's real ref-update shape (branch name, old/new
    // sha) -- already resolved above for the doc-scanner, reused here.
    // Skipped when the doc scanner already decided to hold this push for
    // its own reason -- that reason is reported as-is, this check's
    // ledger update (and any collision finding of its own) simply waits
    // for the next push to this branch rather than racing to report two
    // different hold reasons for the one push.
    if (!scanHold && mark.sessionId) {
      const collision = recordAndCheckCollision({
        owner,
        repo,
        branch: decided[0].branchName,
        sessionId: mark.sessionId,
        oldrev: decided[0].oldrev,
        newrev: decided[0].newrev,
      });
      if (collision.collision) scanHold = collision.reason;
    }
  }

  // Push-rate cap (LEADER-RITHUB idea #2, "No-Volume-Ban Push Gateway",
  // 2026-12-03): the one real unenforced gap found while auditing the
  // "no suspension mechanism exists" pass -- published caps were only
  // ever DISPLAYED (apps/rithub-limits), never enforced on an individual
  // agent token. Scoped to the same one-ref-at-a-time, branch-only shape
  // `rit push`/`rit branch delete` already use elsewhere in this file --
  // a tag push or a multi-ref push is never counted or held by this check
  // (out of scope, not silently widened).
  const singleOrdinaryBranchPush = !anyNeedsHold && !scanHold && decided.length === 1 && decided[0].isBranchRef;
  // RIT-MON (2026-12-05): rithub.dev/pricing is explicit -- Free gets the
  // capped push/commit rate, "Pro, Team, and Enterprise: no push or
  // commit limit at all." Until now this cap applied to every
  // agent-marked login the same way, paying or not -- the real gap this
  // pass closes. A Pro or Team (seated, not seat-cap-blocked) login never
  // touches the cap ledger at all, so it is never recorded against and
  // never held for this reason, exactly matching the promise; a Free
  // login's behavior is completely unchanged from before this pass.
  const planStatus = singleOrdinaryBranchPush ? getPlanStatus(mark.login) : { unlimited: false };
  // Idea #6 (2026-12-03): `mark.capPerHour` is the per-token override a
  // human set at /user/settings/applications (apps/rithub-approvals's
  // setCapForLogin, 10..5000/hour) -- this is the one and only place that
  // override is ever read for enforcement. No override yet set (the
  // common case) falls back to the same global DEFAULT_CAP_PER_HOUR this
  // file always used. Only reached for a Free login -- Pro/Team bypass
  // this (and the override) entirely, since the product promises them no
  // cap at all, not a higher one.
  const capCheck =
    singleOrdinaryBranchPush && !planStatus.unlimited
      ? recordPushAndCheckCap(token, mark.capPerHour > 0 ? mark.capPerHour : DEFAULT_CAP_PER_HOUR)
      : null;
  // RIT-MON (2026-12-05): the literal per-repo-per-day Free cap
  // rithub.dev/pricing publishes ("up to 500 pushes/day per repo") --
  // narrower-window, repo-scoped, account-keyed, and a genuinely
  // different ledger from the hourly per-token governance cap above (see
  // dailyPushCapLedger.mjs's header for why these are kept separate).
  // Both are real, both are checked on every ordinary Free-plan push;
  // either one being exceeded holds the push the same way.
  const dailyCheck =
    singleOrdinaryBranchPush && !planStatus.unlimited ? recordDailyPushAndCheckCap(mark.login, owner, repo) : null;
  const capExceeded = Boolean((capCheck && !capCheck.allowed) || (dailyCheck && !dailyCheck.allowed));

  if (!anyNeedsHold && !capExceeded && !scanHold) {
    // Agent-session token, but nothing here needs a hold (ordinary push
    // to a non-protected branch, under its push-rate cap, scanned clean,
    // or a tag) -- forward exactly what was read. `packBuffer` is set
    // whenever the doc scanner already fully drained `req` to inspect it
    // (the singleBranchPush case); otherwise `req` was never touched and
    // still streams live, same as before this scanner existed.
    if (packBuffer) {
      forwardBuffered(req, res, { headerBytes: buf.subarray(0, headerLength), packBuffer });
    } else {
      passthrough(req, res, { prefix: buf });
    }
    // RIT-BRD: an ordinary push just landed clean -- nudge the preset
    // checker in case this repo's stack hasn't been sniffed yet (it
    // no-ops instantly if a preset is already applied, see
    // rithub-security-presets's own hasApplied check). `fetch()` here is
    // never awaited, so this adds zero latency to the push response above.
    notifyPresetCheck({ owner, repo, token, branch: decided[0].branchName });
    return;
  }

  if (decided.length > 1) {
    // Mixed/multi-ref pushes aren't split across held + passthrough in
    // this pass (matches `rit push`'s own one-branch-at-a-time model) --
    // the real target refs are never touched; nothing is forwarded.
    drainAndDiscard(req);
    sendReceivePackResult(res, {
      sideband: hasSideband(commands[0]?.caps),
      refResults: decided.map((c) => ({ ref: c.ref, ok: false, message: "agent-gateway: push one ref at a time with an agent-session token" })),
    });
    return;
  }

  const cmd = decided[0];
  const sideband = hasSideband(cmd.caps);

  if (cmd.isDelete) {
    drainAndDiscard(req);
    const created = await createPendingApproval({
      token,
      owner,
      repo,
      action: "delete",
      branch: cmd.branchName,
      forced: false,
      reason: "raw `git push` with an agent-session token (server-held, apps/rithub-agent-gateway)",
      sessionId: mark.sessionId,
    });
    if (created.status !== 201) {
      console.error(`agent-gateway: could not register held delete for ${owner}/${repo}/${cmd.branchName}: HTTP ${created.status}`, created.body);
      sendReceivePackResult(res, { sideband, refResults: [{ ref: cmd.ref, ok: false, message: "agent-gateway: could not hold this delete, try again" }] });
      return;
    }
    sendReceivePackResult(res, { sideband, refResults: [{ ref: cmd.ref, ok: false, message: `held for approval, see ${created.body.html_url}` }] });
    return;
  }

  // Force/protected-branch push OR a cap-exceeding ordinary push: register
  // the hold FIRST, then relay the same packfile bytes to the real engine
  // -- but retarget the one rewritten ref-update line at the unprotected
  // staging ref (refs/pending/<id>) instead of the real branch, exactly
  // the ref `rit push`'s own stageHeldPush already stages to. The
  // packfile itself is never parsed or modified, only this one header
  // line is. `forced` is true only for a genuine protected/force case
  // (unchanged behavior) -- a pure cap hold lands as an ordinary,
  // non-force push once a human approves it, same as it would have
  // landed immediately had it arrived under the cap.
  const forced = cmd.needsHold;
  const dailyExceeded = Boolean(dailyCheck && !dailyCheck.allowed);
  const reason = scanHold
    ? scanHold
    : capExceeded
      ? dailyExceeded
        ? `Free plan limit reached: ${dailyCheck.countThisWindow}/${dailyCheck.capPerDay} pushes today on this repo (the cap rithub.dev/pricing publishes) -- held for approval, never suspended. Pro, Team, and Enterprise have no push or commit limit: upgrade at ${RITHUB_BASE_URL}/billing/checkout?plan=pro (apps/rithub-agent-gateway)`
        : `Free plan push-rate cap reached (${capCheck.countThisWindow}/${capCheck.capPerHour} pushes this hour) -- held for approval, never suspended. Pro, Team, and Enterprise have no push or commit limit: upgrade at ${RITHUB_BASE_URL}/billing/checkout?plan=pro (apps/rithub-agent-gateway)`
      : "raw `git push` with an agent-session token (server-held, apps/rithub-agent-gateway)";
  const created = await createPendingApproval({
    token,
    owner,
    repo,
    action: "push",
    branch: cmd.branchName,
    forced,
    reason,
    sessionId: mark.sessionId,
    newrevHint: cmd.newrev,
  });
  if (created.status !== 201) {
    console.error(`agent-gateway: could not register held push for ${owner}/${repo}/${cmd.branchName}: HTTP ${created.status}`, created.body);
    drainAndDiscard(req);
    sendReceivePackResult(res, { sideband, refResults: [{ ref: cmd.ref, ok: false, message: "agent-gateway: could not hold this push, try again" }] });
    return;
  }
  const pendingRef = created.body.pending_ref;
  const zero = "0".repeat(cmd.oldrev.length);
  const payloadText = `${zero} ${cmd.newrev} ${pendingRef}\0${cmd.caps}`;
  const rewrittenHeader = Buffer.concat([encodePktLine(Buffer.from(payloadText, "utf8")), FLUSH_PKT]);

  let landed = false;
  await new Promise((resolve) => {
    const upstreamReq = http.request(
      { host: UPSTREAM_HOST, port: UPSTREAM_PORT, method: "POST", path: req.url, headers: forwardableHeaders(req.headers) },
      (upstreamRes) => {
        landed = upstreamRes.statusCode >= 200 && upstreamRes.statusCode < 300;
        upstreamRes.on("data", () => {}); // never relay the engine's own raw result for a held ref -- we answer below
        upstreamRes.on("end", resolve);
        upstreamRes.on("error", () => resolve());
      }
    );
    upstreamReq.on("error", (err) => {
      console.error(`agent-gateway: staging push to ${pendingRef} failed:`, err.message);
      resolve();
    });
    upstreamReq.write(rewrittenHeader);
    if (packBuffer) {
      // `req` was already fully drained by the doc scanner above --
      // replay the complete buffered packfile instead of piping a
      // stream with nothing left in it.
      upstreamReq.end(packBuffer);
    } else {
      upstreamReq.write(buf.subarray(headerLength));
      req.pipe(upstreamReq);
    }
  });

  if (!landed) {
    sendReceivePackResult(res, { sideband, refResults: [{ ref: cmd.ref, ok: false, message: "agent-gateway: could not stage this push, try again" }] });
    return;
  }
  // The staging push really landed on refs/pending/<id> (we just relayed
  // it to the real engine ourselves) -- flip the approval from
  // "awaiting_push" to "pending" (visible to a human approver) the same
  // way rit push's own stageHeldPush does, via the SAME /confirm route
  // (which independently re-verifies the ref on the remote before
  // trusting it -- never just takes our word for it either).
  const confirmed = await confirmPendingPush({ token, id: created.body.id, newrev: cmd.newrev });
  if (confirmed.status !== 200) {
    console.error(`agent-gateway: staged ${pendingRef} but could not confirm approval ${created.body.id}: HTTP ${confirmed.status}`, confirmed.body);
  }
  sendReceivePackResult(res, { sideband, refResults: [{ ref: cmd.ref, ok: false, message: `held for approval, see ${created.body.html_url}` }] });
}

/** `GET /agent-cost?owner=&repo=` (RIT-ANA, idea 8): "which agent session
 * is costing this repo the most", ranked by real push volume. Access-
 * checked the same "no stored admin credential, every read brings its
 * own token" way apps/rithub-evidence already does -- the caller's own
 * token must show real push access on the real engine before this
 * reveals anything, so this can never be used to probe a repo the caller
 * cannot already see. */
async function handleAgentCost(req, res, url) {
  // Auth is checked BEFORE params: a request with no token is always a
  // plain 401 (don't leak "your params are wrong" to someone who hasn't
  // even authenticated yet). Bad/missing params only produce a 400 once
  // the caller has proven they hold a token at all.
  const authHeader = req.headers.authorization;
  const callerToken = extractToken(authHeader);
  if (!callerToken) {
    res.writeHead(401, { "content-type": "application/json" });
    res.end(JSON.stringify({ error: "an Authorization token with push access to this repo is required" }));
    return;
  }
  const owner = url.searchParams.get("owner");
  const repo = url.searchParams.get("repo");
  if (!owner || !repo) {
    res.writeHead(400, { "content-type": "application/json" });
    res.end(JSON.stringify({ error: "owner and repo query params are required" }));
    return;
  }
  let repoInfo;
  try {
    const checkRes = await fetch(`${RITHUB_BASE_URL}/api/v1/repos/${encodeURIComponent(owner)}/${encodeURIComponent(repo)}`, {
      headers: { authorization: `token ${callerToken}`, "user-agent": "rithub-agent-gateway/0.1" },
      signal: AbortSignal.timeout(8000),
    });
    if (!checkRes.ok) {
      res.writeHead(404, { "content-type": "application/json" });
      res.end(JSON.stringify({ error: "not found" })); // never distinguish "private" from "doesn't exist"
      return;
    }
    repoInfo = await checkRes.json();
  } catch (err) {
    res.writeHead(502, { "content-type": "application/json" });
    res.end(JSON.stringify({ error: `could not verify access: ${err.message}` }));
    return;
  }
  if (!repoInfo?.permissions?.push) {
    res.writeHead(403, { "content-type": "application/json" });
    res.end(JSON.stringify({ error: "this token does not have push access to this repo" }));
    return;
  }
  const table = getCostTable({ owner, repo });
  res.writeHead(200, { "content-type": "application/json", "cache-control": "no-store" });
  res.end(JSON.stringify({ owner, repo, sessions: table }));
}

const server = http.createServer(async (req, res) => {
  try {
    const url = new URL(req.url, `http://${req.headers.host || "localhost"}`);
    if (url.pathname === "/agent-gateway/health") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ ok: true }));
      return;
    }
    if (req.method === "GET" && url.pathname === "/agent-cost") {
      await handleAgentCost(req, res, url);
      return;
    }
    if (req.method === "POST") {
      const m = RECEIVE_PACK_RE.exec(decodeURIComponent(url.pathname));
      if (m) {
        await handleReceivePack(req, res, m[1], m[2]);
        return;
      }
    }
    // Defensive only -- Caddy routes exactly one path pattern here.
    passthrough(req, res);
  } catch (err) {
    console.error("agent-gateway: unhandled error:", err);
    if (!res.headersSent) res.writeHead(500, { "content-type": "text/plain" });
    res.end("agent-gateway: internal error");
  }
});

server.listen(PORT, "127.0.0.1", () => {
  console.log(`rithub-agent-gateway listening on 127.0.0.1:${PORT} -> ${UPSTREAM_HOST}:${UPSTREAM_PORT}, approvals via ${process.env.RITHUB_APPROVALS_URL || "http://127.0.0.1:3361"}, RITHUB_BASE_URL=${RITHUB_BASE_URL}`);
});
