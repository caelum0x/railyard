// `rit change triage` -- the agent-hook feature LEADER-THESIS/the 2026-12
// deep plan both flag as the real, still-unbuilt moat gap: "Changes, not
// PRs" means an agent's work should arrive with the evidence already
// attached, not a hand-written title and body a human has to draft first.
// This command runs the real `git diff` for the current branch against
// its base, scores it with the same deterministic risk flags
// `gtm/tools/git-pr-brief` already uses for a remote PR URL (src/risk.mjs,
// adapted to run locally with zero network calls beyond the one `change
// create` + label calls this makes), and opens the change with a drafted
// title/body plus auto-applied risk labels -- one command, after `rit
// push`, instead of a human opening the host's web UI to write a PR.
import { CliError, currentBranch } from "./init.mjs";
import { resolveRepoArg, requireSession } from "./repo-arg.mjs";
import { apiCall } from "./http.mjs";
import { pullsPath } from "./change.mjs";
import { parseLocalDiff, computeRisk, draftChange, RISK_LABELS } from "./risk.mjs";

function repoPath(r, suffix = "") {
  return `/api/v1/repos/${encodeURIComponent(r.owner)}/${encodeURIComponent(r.repo)}${suffix}`;
}

function runGit(io, cwd, args) {
  const res = io.run("git", args, cwd);
  return res.ok ? res.output : null;
}

async function resolveBase(io, r, options) {
  if (options.base) return options.base;
  const view = await apiCall(io, r.apiUrl, repoPath(r), { method: "GET" }, r.session?.token);
  return view.body?.default_branch ?? "main";
}

/** Finds the one git ref `base` actually resolves to locally -- a plain
 * branch name (`main`) needs `origin/main` once a remote-tracking branch
 * exists; falling back to the bare name keeps this working in a repo with
 * no remote configured yet (e.g. straight off `rit init`). */
function resolveBaseRef(io, cwd, base) {
  const remoteRef = `rithub/${base}`;
  if (io.run("git", ["rev-parse", "--verify", remoteRef], cwd).ok) return remoteRef;
  const originRef = `origin/${base}`;
  if (io.run("git", ["rev-parse", "--verify", originRef], cwd).ok) return originRef;
  if (io.run("git", ["rev-parse", "--verify", base], cwd).ok) return base;
  return null;
}

/** Ensures every risk-flag label this diff fired exists on the repo
 * (creating any missing one) and returns the full set of ids to apply --
 * one extra list call, one create call per genuinely new label name,
 * never more. */
/** Returns `null` (not `[]`) when the token simply can't manage labels at
 * all (e.g. an agent-signup token's default scopes are `write:repository,
 * read:user` -- no `read:issue`/`write:issue` -- confirmed live,
 * 2026-12-04: Rithub's own labels endpoint 403s such a token with
 * "token does not have at least one of required scope(s)
 * required=[read:issue]"), so the caller can tell "nothing to label" apart
 * from "could not check" and skip labeling without crashing either way --
 * the change itself still opens; only the label chips are missing. */
async function ensureLabelIds(io, r, flagCodes) {
  if (!flagCodes.length) return [];
  const list = await apiCall(io, r.apiUrl, repoPath(r, "/labels") + "?limit=100", { method: "GET" }, r.session.token);
  if (list.status !== 200 || !Array.isArray(list.body)) return null;
  const byName = new Map(list.body.map((l) => [l.name, l.id]));
  const ids = [];
  for (const code of flagCodes) {
    const spec = RISK_LABELS[code];
    if (!spec) continue;
    let id = byName.get(spec.name);
    if (id === undefined) {
      const created = await apiCall(
        io,
        r.apiUrl,
        repoPath(r, "/labels"),
        { method: "POST", body: JSON.stringify({ name: spec.name, color: spec.color, description: "Auto-applied by `rit change triage`" }) },
        r.session.token
      );
      if (created.status === 201) id = created.body.id;
      else if (created.status === 422) {
        // Lost a create/list race against a concurrent triage run on the
        // same repo -- re-fetch once rather than failing the whole command
        // over a label that now exists anyway.
        const retry = await apiCall(io, r.apiUrl, repoPath(r, "/labels") + "?limit=100", { method: "GET" }, r.session.token);
        id = Array.isArray(retry.body) ? retry.body.find((l) => l.name === spec.name)?.id : undefined;
      }
    }
    if (id !== undefined) ids.push(id);
  }
  return ids;
}

/** `rit change triage [--head <branch>] [--base <branch>] [--no-labels] [--dry-run]`
 * Returns the same shape `runChangeCreate` does, plus `flags`/`dryRun`. */
export async function runChangeTriage(options, io) {
  const r = resolveRepoArg(io, options);
  if (!options.dryRun) requireSession(r);
  const cwd = options.cwd ?? io.cwd;
  const head = options.head ?? currentBranch(io, cwd);
  if (!head) throw new CliError("could not work out the current branch -- pass --head <branch>", { code: "no_repo" });

  const base = await resolveBase(io, r, options);
  if (head === base) throw new CliError(`the current branch is the same as the base (${base}) -- checkout a feature branch first, or pass --base <branch>`, { code: "invalid_argument" });

  const baseRef = resolveBaseRef(io, cwd, base);
  if (!baseRef) throw new CliError(`could not find "${base}" locally -- run \`git fetch rithub ${base}\` (or \`origin ${base}\`) first`, { code: "no_repo" });

  const diffText = runGit(io, cwd, ["diff", "--no-color", `${baseRef}...${head}`]);
  if (diffText === null) throw new CliError(`\`git diff ${baseRef}...${head}\` failed -- is this a git repository with both refs present?`, { code: "no_repo" });
  if (diffText.trim() === "") throw new CliError(`no difference between ${head} and ${base} -- nothing to open a change for`, { code: "invalid_argument" });

  const logText = runGit(io, cwd, ["log", "--format=%s", `${baseRef}..${head}`]) ?? "";
  const subjects = logText.split("\n").filter(Boolean).reverse(); // oldest first, matches commit order

  const parsed = parseLocalDiff(diffText);
  const flags = computeRisk(diffText, parsed, { largeDiffLines: options.largeDiff ?? 500, manyFilesCount: options.manyFiles ?? 30 });
  const { title, body } = draftChange({ subjects, parsed, flags, headBranch: head, baseBranch: base });

  if (options.dryRun) {
    return { owner: r.owner, repo: r.repo, head, base, dryRun: true, title, body, flags, fileCount: parsed.files.length, additions: parsed.totals.additions, deletions: parsed.totals.deletions };
  }

  const { status, body: created } = await apiCall(
    io,
    r.apiUrl,
    pullsPath(r),
    { method: "POST", body: JSON.stringify({ title: options.title ?? title, body: options.body ?? body, head, base }) },
    r.session.token
  );
  if (status !== 201) throw new CliError(`could not open a change from ${head} into ${base} (HTTP ${status}): ${created?.message ?? "unknown error"}`, { code: "create_failed" });

  let appliedLabels = [];
  let labelsSkipped = null;
  if (!options.noLabels && flags.length) {
    const flagCodes = flags.map((f) => f.code);
    const ids = await ensureLabelIds(io, r, flagCodes);
    if (ids === null) {
      labelsSkipped = "this token can't manage labels (needs read:issue/write:issue scope) -- the change opened without them";
    } else if (ids.length) {
      const labelRes = await apiCall(io, r.apiUrl, repoPath(r, `/issues/${created.number}/labels`), { method: "POST", body: JSON.stringify({ labels: ids }) }, r.session.token);
      if (labelRes.status === 200 || labelRes.status === 201) appliedLabels = flagCodes.map((c) => RISK_LABELS[c]?.name).filter(Boolean);
    }
  }

  return { owner: r.owner, repo: r.repo, number: created.number, head, base, html_url: created.html_url, flags, appliedLabels, labelsSkipped };
}
