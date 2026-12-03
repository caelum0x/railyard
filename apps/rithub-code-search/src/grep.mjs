// Runs `git grep` on a bare repo inside the app container (the `deploy` user
// cannot read the repo volume directly; `docker exec` is the same access path
// rithub-limits already uses for Postgres). Arguments go through execFile as
// an array, never a shell, and every pattern is passed after `-e` so it can
// never be read as an option. Case-insensitive, binary files skipped.
//
// Multi-word queries are AND'd: each word becomes its own `-e` pattern and
// `--all-match` keeps only files where every pattern matches somewhere (git
// grep's own file-level AND; a line still only needs to match one pattern to
// be shown). An optional regex mode drops the fixed-string flag and treats
// the whole query as one extended-regex pattern instead of splitting on
// whitespace -- the existing `timeoutMs` (passed straight to `execFile`,
// which kills the `docker exec` process on expiry) is the guard against a
// pathological pattern or a huge match set hanging the request either way.

import { execFile } from "node:child_process";

const CONTAINER = process.env.RITHUB_APP_CONTAINER || "rithub-server-app";
const REPO_ROOT = process.env.RITHUB_REPO_ROOT || "/data/git/repositories";
const LINE_RE = /^HEAD:(.+?):(\d+):(.*)$/;
const MAX_LINE = 300;
const MAX_TERMS = 8; // caps the --all-match arg list; extra words beyond this are dropped, not errored
const MAX_BUFFER = 6 * 1024 * 1024; // see the maxBuffer-overflow handling below

function gitDirFor(owner, repo) {
  return `${REPO_ROOT}/${owner.toLowerCase()}/${repo.toLowerCase()}.git`;
}

/**
 * @param {string[]} patterns one pattern (regex mode, or a single-word query) or several (AND'd)
 * @returns {Promise<Array<{path:string, line:number, text:string}>>}
 */
export function grepRepo(owner, repo, patterns, { perFile = 5, maxHits = 50, timeoutMs = 6000, regex = false, pathspecs = [] } = {}) {
  const terms = (Array.isArray(patterns) ? patterns : [patterns]).filter(Boolean).slice(0, MAX_TERMS);
  const gitDir = gitDirFor(owner, repo);
  const patternArgs = terms.flatMap((p) => ["-e", p]);
  const args = [
    "exec", "-u", "git", CONTAINER,
    "git", `--git-dir=${gitDir}`, "grep", "-I", "-n", "-i", regex ? "-E" : "-F", `--max-count=${perFile}`,
    ...(terms.length > 1 ? ["--all-match"] : []),
    ...patternArgs,
    "HEAD", "--", ...pathspecs,
  ];
  return new Promise((resolve, reject) => {
    execFile("docker", args, { timeout: timeoutMs, maxBuffer: MAX_BUFFER }, (err, stdout) => {
      if (err) {
        // A common word on a large repo (e.g. "function" on a multi-hundred-MB
        // tree) can produce more raw grep output than any sane buffer cap --
        // Node kills the process and calls back with an error, but still hands
        // back everything it collected before the cutoff (verified: `stdout`
        // is non-empty here). This is not a search failure, just a truncated
        // one -- fixed 2026-12-03: previously this fell through to a hard
        // "search failed" for every such query (`err.killed` is NOT set to
        // true for this error class on Node 20, unlike a real timeout kill,
        // so the existing `err.killed` check below never caught it).
        const overflowed = err.code === "ERR_CHILD_PROCESS_STDIO_MAXBUFFER" || /maxBuffer/i.test(String(err.message));
        if (!overflowed) {
          // git grep exits 1 for "no matches"; anything else with no output is a real error.
          if (err.code === 1) return resolve([]);
          if (err.killed) return reject(new Error("search timed out"));
          if (/does not have any commits|bad revision|unknown revision|not a git repository/i.test(String(err.message))) return resolve([]);
          return reject(new Error("search failed"));
        }
      }
      const hits = [];
      for (const raw of String(stdout || "").split("\n")) {
        const m = LINE_RE.exec(raw);
        if (!m) continue;
        hits.push({ path: m[1], line: Number(m[2]), text: m[3].length > MAX_LINE ? `${m[3].slice(0, MAX_LINE)}…` : m[3] });
        if (hits.length >= maxHits) break;
      }
      resolve(hits);
    });
  });
}

/**
 * The commit timestamp of the last change to one file, for the recency boost
 * in rank.mjs. Deliberately cheap and best-effort: a short timeout, and any
 * failure resolves `null` (no boost) rather than rejecting -- this must never
 * be able to fail a search, only slightly re-order it.
 * @returns {Promise<number|null>} seconds since the last commit touching `path`, or null
 */
export function fileCommitAgeSec(owner, repo, path, { timeoutMs = 2000 } = {}) {
  const gitDir = gitDirFor(owner, repo);
  const args = ["exec", "-u", "git", CONTAINER, "git", `--git-dir=${gitDir}`, "log", "-1", "--format=%ct", "HEAD", "--", path];
  return new Promise((resolve) => {
    execFile("docker", args, { timeout: timeoutMs, maxBuffer: 4096 }, (err, stdout) => {
      if (err || !stdout || !stdout.trim()) return resolve(null);
      const ts = Number(stdout.trim());
      if (!Number.isFinite(ts) || ts <= 0) return resolve(null);
      resolve(Math.max(0, Date.now() / 1000 - ts));
    });
  });
}

// Extensions grouped by a short `lang` query param. Intentionally small and
// obvious -- an unrecognized `lang` value is ignored (no pathspec filter)
// rather than erroring, so it can never turn a working search into a 400.
export const LANG_EXTENSIONS = {
  js: ["*.js", "*.mjs", "*.cjs", "*.jsx"],
  ts: ["*.ts", "*.tsx"],
  py: ["*.py"],
  go: ["*.go"],
  rs: ["*.rs"],
  java: ["*.java"],
  kt: ["*.kt", "*.kts"],
  swift: ["*.swift"],
  rb: ["*.rb"],
  php: ["*.php"],
  c: ["*.c", "*.h"],
  cpp: ["*.cpp", "*.cc", "*.cxx", "*.hpp", "*.hh"],
  css: ["*.css", "*.scss"],
  html: ["*.html", "*.htm"],
  sh: ["*.sh", "*.bash"],
  sql: ["*.sql"],
  json: ["*.json"],
  yaml: ["*.yml", "*.yaml"],
  md: ["*.md"],
};

export function langPathspecs(lang) {
  if (!lang) return [];
  const key = String(lang).trim().toLowerCase();
  return LANG_EXTENSIONS[key] || [];
}
