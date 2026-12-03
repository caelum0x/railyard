// Offline, deterministic diff analysis for `rit change triage` -- the
// agent-hook half of what LEADER-THESIS calls "Changes, not PRs": an agent
// that just finished a task should not have to hand-write a PR title and
// body before a human can review it. This module turns a local `git diff`
// into the same shape of structured risk flags `gtm/tools/git-pr-brief`
// already computes for a remote PR URL (same algorithm, adapted here to
// run on text `rit` already has locally -- no network fetch, no extra
// process -- so `rit change triage` works the instant a branch is pushed,
// with nothing to configure).
//
// Deliberately heuristic and free: no AI call, no server round trip
// beyond the one `change create` this feeds. False positives are
// expected and fine -- a flag means "a human should glance here", not
// "this is definitely a problem".

const LOCKFILES = [
  /^package-lock\.json$/,
  /^yarn\.lock$/,
  /^pnpm-lock\.yaml$/,
  /^Cargo\.lock$/,
  /^Gemfile\.lock$/,
  /^poetry\.lock$/,
  /^composer\.lock$/,
  /^go\.sum$/,
];

const MIGRATION_PATTERNS = [/\/migrations?\//i, /\/db\/migrate\//i, /schema\.(sql|prisma)$/i, /\.sql$/i];

const CI_PATTERNS = [/^\.github\/workflows\//, /^\.gitlab-ci\.ya?ml$/, /^Jenkinsfile$/, /^\.circleci\//, /^\.drone\.ya?ml$/];

const ENV_PATTERNS = [/^\.env(\..+)?$/, /\/\.env(\..+)?$/];

const TEST_PATTERNS = [/(^|\/)(test|tests|__tests__|spec|specs)\//i, /\.(test|spec)\.[jt]sx?$/i, /_test\.[a-z]+$/i, /_spec\.[a-z]+$/i];

const SOURCE_EXT = /\.(js|jsx|ts|tsx|py|rb|go|rs|java|kt|swift|c|cc|cpp|cs|php)$/i;

const SECRET_LINE_PATTERNS = [
  /AKIA[0-9A-Z]{16}/,
  /-----BEGIN (RSA |EC |OPENSSH |DSA |)PRIVATE KEY-----/,
  /\b(api[_-]?key|secret[_-]?key|access[_-]?token|client[_-]?secret)\s*[=:]\s*["']?[A-Za-z0-9_\-/+]{16,}/i,
  /\bpassword\s*[=:]\s*["']?\S{6,}/i,
  /ghp_[A-Za-z0-9]{36}/,
  /sk-[A-Za-z0-9]{20,}/,
];

function newFile(path) {
  return { path, additions: 0, deletions: 0, binary: false, newFile: false, deletedFile: false };
}

/** Minimal unified-diff parser for the text `git diff` already printed --
 * no shelling out a second time, no dependency. */
export function parseLocalDiff(diffText) {
  const files = [];
  let current = null;
  for (const line of diffText.split("\n")) {
    const headerMatch = line.match(/^diff --git a\/(.+?) b\/(.+)$/);
    if (headerMatch) {
      current = newFile(headerMatch[2]);
      files.push(current);
      continue;
    }
    if (!current) continue;
    if (line.startsWith("new file mode")) { current.newFile = true; continue; }
    if (line.startsWith("deleted file mode")) { current.deletedFile = true; continue; }
    if (line.startsWith("Binary files ") || line.startsWith("GIT binary patch")) { current.binary = true; continue; }
    if (line.startsWith("+++ /dev/null")) { current.deletedFile = true; continue; }
    if (line.startsWith("--- /dev/null")) { current.newFile = true; continue; }
    if (line.startsWith("+") && !line.startsWith("+++")) { current.additions += 1; continue; }
    if (line.startsWith("-") && !line.startsWith("---")) { current.deletions += 1; continue; }
  }
  const totals = files.reduce(
    (acc, f) => {
      acc.additions += f.additions;
      acc.deletions += f.deletions;
      if (f.binary) acc.binaryFiles += 1;
      return acc;
    },
    { additions: 0, deletions: 0, binaryFiles: 0 }
  );
  return { files, totals };
}

function matchesAny(path, patterns) {
  return patterns.some((p) => p.test(path));
}

function findPossibleSecrets(diffText) {
  const matches = [];
  for (const rawLine of diffText.split("\n")) {
    if (!rawLine.startsWith("+") || rawLine.startsWith("+++")) continue;
    const line = rawLine.slice(1);
    if (SECRET_LINE_PATTERNS.some((p) => p.test(line))) matches.push(line.trim().slice(0, 120));
  }
  return matches;
}

/** Same flag codes as `git-pr-brief`, so an agent or a human already
 * reading one output shape learns the other for free. */
export function computeRisk(diffText, { files, totals }, { largeDiffLines = 500, manyFilesCount = 30 } = {}) {
  const flags = [];
  const changedPaths = files.map((f) => f.path);

  const lockfilesChanged = changedPaths.filter((p) => matchesAny(p, LOCKFILES));
  if (lockfilesChanged.length) flags.push({ code: "LOCKFILE_CHANGED", files: lockfilesChanged });

  const envChanged = changedPaths.filter((p) => matchesAny(p, ENV_PATTERNS));
  if (envChanged.length) flags.push({ code: "ENV_FILE_CHANGED", files: envChanged });

  const migrationsChanged = changedPaths.filter((p) => matchesAny(p, MIGRATION_PATTERNS));
  if (migrationsChanged.length) flags.push({ code: "MIGRATION_CHANGED", files: migrationsChanged });

  const ciChanged = changedPaths.filter((p) => matchesAny(p, CI_PATTERNS));
  if (ciChanged.length) flags.push({ code: "CI_CONFIG_CHANGED", files: ciChanged });

  const totalChangedLines = totals.additions + totals.deletions;
  if (totalChangedLines > largeDiffLines) flags.push({ code: "LARGE_DIFF", totalChangedLines });

  if (files.length > manyFilesCount) flags.push({ code: "MANY_FILES", fileCount: files.length });

  const sourceChanged = changedPaths.some((p) => SOURCE_EXT.test(p) && !matchesAny(p, TEST_PATTERNS));
  const testsChanged = changedPaths.some((p) => matchesAny(p, TEST_PATTERNS));
  if (sourceChanged && !testsChanged) flags.push({ code: "NO_TESTS_WITH_SOURCE" });

  const secretMatches = findPossibleSecrets(diffText);
  if (secretMatches.length) flags.push({ code: "POSSIBLE_SECRET", samples: secretMatches.slice(0, 5), count: secretMatches.length });

  return flags;
}

/** One label name + color per flag code -- `rit change triage` creates
 * these on the repo (if missing) and applies them, so the risk a human
 * would otherwise have to read a diff to find shows up as a colored chip
 * on the Changes list before they open it at all. */
export const RISK_LABELS = {
  LOCKFILE_CHANGED: { name: "risk: lockfile", color: "fbca04" },
  ENV_FILE_CHANGED: { name: "risk: env file", color: "d93f0b" },
  MIGRATION_CHANGED: { name: "risk: db migration", color: "d93f0b" },
  CI_CONFIG_CHANGED: { name: "risk: ci config", color: "fbca04" },
  LARGE_DIFF: { name: "risk: large diff", color: "c5def5" },
  MANY_FILES: { name: "risk: many files", color: "c5def5" },
  NO_TESTS_WITH_SOURCE: { name: "risk: no tests", color: "fbca04" },
  POSSIBLE_SECRET: { name: "risk: possible secret", color: "b60205" },
};

function flagLine(flag) {
  switch (flag.code) {
    case "LOCKFILE_CHANGED": return `Lockfile changed: ${flag.files.join(", ")}`;
    case "ENV_FILE_CHANGED": return `.env-shaped file changed: ${flag.files.join(", ")}`;
    case "MIGRATION_CHANGED": return `Database migration/schema touched: ${flag.files.join(", ")}`;
    case "CI_CONFIG_CHANGED": return `CI config changed: ${flag.files.join(", ")}`;
    case "LARGE_DIFF": return `Large diff: ${flag.totalChangedLines} lines changed`;
    case "MANY_FILES": return `Many files: ${flag.fileCount} files touched`;
    case "NO_TESTS_WITH_SOURCE": return "Source changed with no matching test file in this diff";
    case "POSSIBLE_SECRET": return `Possible secret in an added line (${flag.count} match${flag.count === 1 ? "" : "es"}, not confirmed)`;
    default: return flag.code;
  }
}

/** Builds the auto-draft title + Markdown body an agent would otherwise
 * have to write by hand. `subjects` is the list of commit subjects in the
 * range (head not in base), oldest first. */
export function draftChange({ subjects, parsed, flags, headBranch, baseBranch }) {
  const realSubjects = subjects.filter((s) => s && !/^(wip|fixup!|squash!)/i.test(s));
  const title =
    realSubjects.length === 1
      ? realSubjects[0]
      : realSubjects.length > 1
        ? realSubjects[0]
        : `Changes from ${headBranch}`;

  const fileLines = parsed.files
    .slice(0, 50)
    .map((f) => `- \`${f.path}\`${f.newFile ? " (new)" : f.deletedFile ? " (deleted)" : ""} +${f.additions} -${f.deletions}`);
  const truncatedNote = parsed.files.length > 50 ? `\n- ...and ${parsed.files.length - 50} more file(s)` : "";

  const bodyParts = [];
  if (realSubjects.length > 1) {
    bodyParts.push("## Summary\n" + realSubjects.map((s) => `- ${s}`).join("\n"));
  }
  bodyParts.push(
    `## Files changed (${parsed.files.length}, +${parsed.totals.additions} -${parsed.totals.deletions})\n` +
      fileLines.join("\n") +
      truncatedNote
  );
  if (flags.length) {
    bodyParts.push("## Risk flags\n" + flags.map((f) => `- ${flagLine(f)}`).join("\n"));
  } else {
    bodyParts.push("## Risk flags\nNone of the deterministic checks fired (no lockfile/env/migration/CI-config change, no missing-test pairing, no secret-shaped added line).");
  }
  bodyParts.push(
    `## Evidence\nRun \`rit evidence report -- <test command>\` (or install \`rit evidence hook install\` once) to attach real command output to this change before a human reviews it.`
  );
  bodyParts.push(`---\nDrafted automatically by \`rit change triage\` from ${headBranch} -> ${baseBranch}. Edit before merging if anything here is wrong.`);

  return { title: title.slice(0, 250), body: bodyParts.join("\n\n") };
}
