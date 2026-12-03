// RIT-LEG: AGENTS.md / CLAUDE.md / .mcp.json secret scanner, run at push
// time in the same receive-pack hold point apps/rithub-agent-gateway/bin/
// start.mjs already built for push-rate caps and protected-branch holds
// (pushCapLedger.mjs). Real gap this closes (plans/railyard.md "IDEAS
// 2026-12-04", score 2.61): a coding agent routinely writes its own
// provider key or a copied `.env` value straight into AGENTS.md/CLAUDE.md
// (the files it reads on every session) or a bearer token into
// `.mcp.json`'s server config, and nothing on the push path ever looked
// at that content before today.
//
// Detection rules below are a direct port of the credential-shape regexes
// in `recoder.xyz/backend/src/domains/conductor/services/
// security-scan.service.ts` (`SECRET_RULES` + `SECRET_ASSIGNMENT`) --
// that service, not a file literally named `secret-detector.ts` (no such
// file exists in that repo as of 2026-12-04; this is the real, live
// equivalent, same author, same product). One addition beyond that port:
// a Shannon-entropy check over any long quoted literal, since
// security-scan.service.ts's rules are all named-shape/named-var matches
// and a bare high-entropy token with no recognizable prefix (e.g. a raw
// Supabase service-role JWT segment pasted without its `eyJ` header, or a
// vendor key format not in the list below) would otherwise pass clean.
//
// Fail-closed for a genuine finding: this NEVER silently redacts and
// lets the push through. It blocks outright with a plain-language message
// naming the file, the line number, and the kind of secret -- the one
// thing the owner's build brief explicitly called out ("never silently
// redact"). A line can be exempted with an inline allow-list marker (see
// `ALLOW_MARKER` below) for a confirmed false positive.
import { parsePackObjects, commitTreeSha, parseTreeEntries } from "./gitPackReader.mjs";
import { resolveObjectBySha } from "./dockerGitObject.mjs";

/** Root-level files this scanner reads on every push that touches them --
 * deliberately root-only (AGENTS.md/CLAUDE.md/.mcp.json are always read
 * from an agent's working-directory root; a copy nested in a subfolder is
 * out of scope for this pass, same "narrow and real, not exhaustive SAST"
 * stance the ported file documents about itself). */
export const WATCHED_FILES = ["AGENTS.md", "CLAUDE.md", ".mcp.json"];

/** A line containing this substring anywhere is never reported, even if it
 * also matches a rule below -- the owner's build brief asked for an
 * explicit allow-list path for confirmed false positives (a fixture, a
 * redacted example key in docs, etc). Works in markdown via an HTML
 * comment (`<!-- rithub-secret-scan:allow -->`) and in `.mcp.json` by
 * putting the marker in a same-line string value (JSON has no comment
 * syntax, so the marker just needs to appear somewhere on that line). */
export const ALLOW_MARKER = "rithub-secret-scan:allow";

/** Ported verbatim (rule names + patterns) from security-scan.service.ts's
 * `SECRET_RULES`, which itself favors precision: every pattern is a
 * specific, well-known credential shape, not a generic "looks random"
 * guess (that job is the entropy check below). */
const SECRET_RULES = [
  { rule: "private-key", pattern: /-----BEGIN (?:RSA |EC |OPENSSH |DSA |PGP )?PRIVATE KEY-----/ },
  { rule: "aws-access-key", pattern: /\bAKIA[0-9A-Z]{16}\b/ },
  { rule: "aws-secret-key", pattern: /\baws_secret_access_key\b\s*[=:]\s*['"]?[A-Za-z0-9/+]{40}['"]?/i },
  { rule: "github-token", pattern: /\bgh[posru]_[A-Za-z0-9]{36,}\b/ },
  { rule: "github-fine-grained", pattern: /\bgithub_pat_[A-Za-z0-9_]{60,}\b/ },
  { rule: "slack-token", pattern: /\bxox[baprs]-[A-Za-z0-9-]{10,}\b/ },
  { rule: "slack-app-token", pattern: /\bxapp-[0-9]-[A-Za-z0-9-]{20,}\b/ },
  { rule: "openai-key", pattern: /\bsk-[A-Za-z0-9_-]{20,}\b/ },
  { rule: "google-api-key", pattern: /\bAIza[0-9A-Za-z_-]{35}\b/ },
  { rule: "stripe-key", pattern: /\b[rs]k_(?:live|test)_[0-9A-Za-z]{16,}\b/ },
  { rule: "jwt", pattern: /\beyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\b/ },
  // Rithub-specific additions, same shape family (hosted services this
  // repo's own stack and its "vibe-coding security presets" (RIT-BRD)
  // sibling feature are built around, so a key for one of them pasted
  // into an agent doc is the single most likely real incident here):
  { rule: "supabase-service-role-anon", pattern: /\bsb[ps]_[A-Za-z0-9_-]{20,}\b/ },
  { rule: "scribase-key", pattern: /\bscb_(?:live|test)_[A-Za-z0-9]{20,}\b/ },
];

/** Ported from `SECRET_ASSIGNMENT` -- a secret-named variable assigned a
 * long, static, quoted literal. */
const SECRET_ASSIGNMENT =
  /\b(?:password|passwd|secret|api[_-]?key|apikey|access[_-]?token|auth[_-]?token|client[_-]?secret|private[_-]?key|service[_-]?role)\b\s*[=:]\s*['"][^'"\s]{12,}['"]/i;

/** New in this port (not present in security-scan.service.ts): Shannon
 * entropy over long quoted literals, to catch a bare high-entropy token
 * with no recognizable vendor prefix and no secret-named variable next to
 * it -- e.g. a value pasted straight after a generic key like
 * `"token": "..."` is already caught by SECRET_ASSIGNMENT, but a raw
 * value dropped into prose ("use this: 7xQ..." ) is not. Threshold (4.0
 * bits/char, min length 24) matches the common detect-secrets/trufflehog
 * default for base64/hex-alphabet strings -- tuned for precision over
 * recall, since a false positive here BLOCKS a push outright. */
const ENTROPY_TOKEN_RE = /\b[A-Za-z0-9+/_=.-]{24,100}\b/g;
const ENTROPY_THRESHOLD = 4.0;

export function shannonEntropy(str) {
  const counts = new Map();
  for (const ch of str) counts.set(ch, (counts.get(ch) || 0) + 1);
  let entropy = 0;
  for (const count of counts.values()) {
    const p = count / str.length;
    entropy -= p * Math.log2(p);
  }
  return entropy;
}

/** A handful of charset-valid but never-secret tokens an entropy scan
 * would otherwise flag constantly in exactly these 3 files -- git commit
 * SHAs (40 hex chars, low-but-not-trivially-low entropy on short hex
 * runs), and the standard "no newline at end of file" markers are not
 * real risks; excluding them keeps the entropy rule usable instead of
 * noisy enough to get disabled. */
function looksLikeKnownBenignToken(token) {
  return /^[0-9a-f]{40}$/i.test(token) /* git sha */ || /^https?:\/\//i.test(token);
}

function redact(rule, matched) {
  const head = matched.slice(0, 4);
  return `${rule}: ${head}…(${matched.length} chars)`;
}

/**
 * Scans one file's full text content (not a diff -- this runs at push
 * time against the file's current state in the pushed commit, so it
 * catches a secret that's been sitting there since before this scanner
 * existed, not just newly-added lines) for secrets. Returns
 * `{ rule, file, line, evidence }[]`, never the real secret value.
 */
export function scanTextForSecrets(content, file) {
  const findings = [];
  const lines = content.split("\n");
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (line.includes(ALLOW_MARKER)) continue;
    let matched = null;
    for (const r of SECRET_RULES) {
      const m = r.pattern.exec(line);
      if (m) {
        matched = { rule: r.rule, value: m[0] };
        break;
      }
    }
    if (!matched) {
      const m = SECRET_ASSIGNMENT.exec(line);
      if (m) matched = { rule: "generic-secret", value: m[0] };
    }
    if (!matched) {
      let m;
      ENTROPY_TOKEN_RE.lastIndex = 0;
      while ((m = ENTROPY_TOKEN_RE.exec(line))) {
        const token = m[0];
        if (looksLikeKnownBenignToken(token)) continue;
        if (shannonEntropy(token) >= ENTROPY_THRESHOLD) {
          matched = { rule: "high-entropy-token", value: token };
          break;
        }
      }
    }
    if (!matched) continue;
    findings.push({ rule: matched.rule, file, line: i + 1, evidence: redact(matched.rule, matched.value) });
  }
  return findings;
}

/** One human-plain-language line per finding, naming the exact file, line
 * and kind of secret -- never the secret value itself. This is the
 * message the brief asked to put in the push rejection, not a generic
 * "push blocked" with no detail. */
export function formatBlockMessage(findings) {
  const lines = findings.map(
    (f) => `agent-gateway: blocked -- ${f.file}:${f.line} looks like a ${f.rule} (${f.evidence}). Remove it and push again.`
  );
  return lines.join(" | ");
}

/**
 * The orchestration entry point `bin/start.mjs` calls for a single
 * ordinary branch push. Resolves the 3 watched root files' content at the
 * pushed commit, first purely from the pushed packfile, then -- for
 * whatever a thin delta leaves unresolved -- by reading the exact base
 * object straight out of the engine's own object store by its SHA
 * (dockerGitObject.mjs's `resolveObjectBySha`, via `docker exec`, the
 * same access path apps/rithub-code-search already uses in production).
 * Resolving by the delta's own base sha (not "whatever this branch's
 * current tip looks like over REST") is deliberate: a real live test of
 * this scanner (2026-12-04) found a thin pack can delta against an object
 * that only exists because an EARLIER push from the same agent session
 * landed in the object store under a `refs/pending/<id>` staging ref
 * (this gateway's own force/protected-branch hold mechanism) rather than
 * any branch this push targets -- fetching "current content at ref X"
 * misses that case outright; reading the object store by sha does not.
 *
 * Returns one of:
 *   `{ decision: "allow" }`                              -- clean, or none of the 3 files are touched.
 *   `{ decision: "block", message }`                      -- a real finding; the push must be rejected outright.
 *   `{ decision: "hold", reason }`                         -- could not fully resolve content (true edge case);
 *                                                             falls back to the EXISTING human-approval hold path
 *                                                             rather than ever guessing.
 */
export async function scanPushForSecretDocs({ owner, repo, branch, token, newrev, packBuffer }) {
  let bySha;
  // `resolveExternalBase` plugs into gitPackReader.mjs's second resolution
  // phase: whenever a REF_DELTA's base object isn't inside this pack (a
  // genuinely thin delta), this is asked for that EXACT base sha, reads it
  // straight from the engine's object store by sha (works whether or not
  // any ref currently points to it), and the pack reader then APPLIES the
  // delta itself to reconstruct the real target object. Looking the base
  // up by sha (not guessing "whatever a named ref currently looks like")
  // is what makes this correct for a brand-new commit whose parent only
  // just landed moments earlier on the SAME push sequence.
  const resolveExternalBase = async (baseSha) => {
    try {
      return await resolveObjectBySha(owner, repo, baseSha);
    } catch {
      return null; // a real error (timeout/docker trouble) just means this base stays unresolved, same as "not found".
    }
  };

  try {
    ({ bySha } = await parsePackObjects(packBuffer, { resolveExternalBase }));
  } catch (err) {
    return { decision: "hold", reason: `agent-doc-scanner: could not parse the pushed packfile (${err.message}) -- held for human review` };
  }

  // A final direct-by-sha check for the commit/tree themselves (not a
  // delta base lookup) -- covers the rare case where the exact object the
  // commit or tree needs already exists verbatim in the store (e.g. an
  // idempotent re-push) but didn't come through the delta-resolution path
  // above at all.
  const resolveAny = async (sha) => {
    const fromPack = bySha.get(sha);
    if (fromPack) return fromPack;
    try {
      return await resolveObjectBySha(owner, repo, sha);
    } catch {
      return undefined;
    }
  };

  const commit = await resolveAny(newrev);
  if (!commit) {
    return { decision: "hold", reason: "agent-doc-scanner: could not resolve the pushed commit object -- held for human review" };
  }
  if (commit.type !== "commit") {
    // An annotated tag or other ref-update shape already out of scope
    // upstream in start.mjs -- not this scanner's job.
    return { decision: "allow" };
  }
  const treeSha = commitTreeSha(commit.data);
  const tree = treeSha ? await resolveAny(treeSha) : null;
  if (treeSha && !tree) {
    return { decision: "hold", reason: "agent-doc-scanner: could not resolve the pushed tree object -- held for human review" };
  }
  if (!tree) return { decision: "allow" }; // no tree at all (shouldn't happen for a branch commit) -- nothing to scan.

  const entries = parseTreeEntries(tree.data);
  const findings = [];
  const stillUnresolved = [];

  for (const path of WATCHED_FILES) {
    const blobSha = entries.get(path);
    if (!blobSha) continue; // file doesn't exist at this commit -- nothing to scan.

    const blob = await resolveAny(blobSha);
    if (!blob) {
      stillUnresolved.push(path);
      continue;
    }

    findings.push(...scanTextForSecrets(blob.data.toString("utf8"), path));
  }

  if (stillUnresolved.length > 0) {
    return {
      decision: "hold",
      reason: `agent-doc-scanner: could not fully verify ${stillUnresolved.join(", ")} content against this push's packfile -- held for human review`,
    };
  }
  if (findings.length > 0) {
    return { decision: "block", message: formatBlockMessage(findings), findings };
  }
  return { decision: "allow" };
}
