// RIT-BRD: loads the preset definitions from
// apps/rithub-server/custom/presets/*.json (deployed alongside the
// engine's own custom overlay at /srv/rithub-server/custom/presets on
// railyard-box -- same directory the SEO pages and llms.txt already live
// under, see plans/railyard.md RIT-GEO wave10), matches a repo's
// package.json dependencies against each preset's `detect.anyDependency`
// list, and translates a matched preset's plain-language branch
// protection intent into the engine's own `CreateBranchProtectionOption`
// field names (apps/rithub-server/custom/public/assets/api/
// swagger.rithub.v1.json confirms the exact field names used below --
// `branch_name`/`rule_name`, not `branch`).
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";

const PRESETS_DIR = process.env.RITHUB_PRESETS_DIR || "/srv/rithub-server/custom/presets";

let cache = null;
let cacheAt = 0;
const CACHE_MS = 60_000; // presets change rarely; a human editing a preset JSON on disk picks up within a minute, never requires a restart.

function loadAll() {
  if (cache && Date.now() - cacheAt < CACHE_MS) return cache;
  const files = readdirSync(PRESETS_DIR).filter((f) => f.endsWith(".json"));
  cache = files.map((f) => JSON.parse(readFileSync(join(PRESETS_DIR, f), "utf8")));
  cacheAt = Date.now();
  return cache;
}

/** Parses package.json text and returns the lowercase set of every
 * dependency name across dependencies/devDependencies/peerDependencies --
 * matching is presence-only (any version), since the preset cares about
 * "is this stack in play", not a specific version range. */
export function dependencyNames(packageJsonText) {
  let parsed;
  try {
    parsed = JSON.parse(packageJsonText);
  } catch {
    return new Set();
  }
  const names = new Set();
  for (const field of ["dependencies", "devDependencies", "peerDependencies"]) {
    const deps = parsed?.[field];
    if (deps && typeof deps === "object") {
      for (const name of Object.keys(deps)) names.add(name.toLowerCase());
    }
  }
  return names;
}

/** Returns the first preset whose `detect.anyDependency` list intersects
 * the repo's actual dependency names, or `null` if none match. First
 * match wins -- the 2 presets shipped so far (nextjs-supabase,
 * expo-scribase) target disjoint stacks (Next vs Expo), so order never
 * matters today; a future preset with real overlap should say so in its
 * own `comment` field rather than relying on list order. */
export function detectPreset(packageJsonText) {
  const deps = dependencyNames(packageJsonText);
  if (deps.size === 0) return null;
  for (const preset of loadAll()) {
    const signals = preset.detect?.anyDependency || [];
    if (signals.some((s) => deps.has(s.toLowerCase()))) return preset;
  }
  return null;
}

export function getPresetById(id) {
  return loadAll().find((p) => p.id === id) || null;
}

/** Translates a preset's plain `branchProtection` block into the engine's
 * own `CreateBranchProtectionOption` body. `<default>` is resolved by the
 * caller (it needs the repo's real default branch name, which this pure
 * function doesn't have). */
export function toBranchProtectionBody(preset, defaultBranchName) {
  const bp = preset.branchProtection;
  if (!bp) return null;
  const branchName = bp.branch === "<default>" ? defaultBranchName : bp.branch;
  return {
    rule_name: `rithub-security-preset-${preset.id}`,
    branch_name: branchName,
    enable_push: Boolean(bp.enablePush),
    enable_merge_whitelist: Boolean(bp.enableMergeWhitelist),
    required_approvals: bp.requirePullRequest ? Number(bp.requiredApprovals || 1) : 0,
    block_on_official_review_requests: Boolean(bp.blockOnOfficialReviewRequests),
    dismiss_stale_approvals: Boolean(bp.dismissStaleApprovals),
    require_signed_commits: Boolean(bp.requireSignedCommits),
  };
}
