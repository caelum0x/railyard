// The gh-parity command surface added on top of the original
// init/claim/login/logout/whoami/clone/repo-create/push set (that part
// stays in src/cli.mjs, unchanged). Every command here is repo-scoped
// unless noted, takes `--repo <owner/name>` to override inferring the repo
// from the current directory's git remote, and `--json` for machine output.
import { CliError } from "./init.mjs";
import { toKey, parseFlags } from "./cli.mjs";
import { runIssueList, runIssueView, runIssueCreate, runIssueClose, runIssueReopen, runIssueEdit, runIssueComment } from "./issue.mjs";
import { runChangeList, runChangeView, runChangeCreate, runChangeClose, runChangeMerge, runChangeComment, runChangeDiff, runChangeReviewApprove, runChangeCheckout } from "./change.mjs";
import { runChangeTriage } from "./triage.mjs";
import { runRequestReview } from "./reviewRequest.mjs";
import { runReleaseList, runReleaseView, runReleaseCreate, runReleaseDelete } from "./release.mjs";
import { runBranchList, runBranchDelete, runBranchProtect } from "./branch.mjs";
import { runLabelList, runLabelCreate } from "./label.mjs";
import { runMilestoneList, runMilestoneCreate } from "./milestone.mjs";
import { runKeyList, runKeyAdd } from "./ssh-key.mjs";
import { runSecretList, runSecretSet } from "./secret.mjs";
import { runWebhookList, runWebhookCreate } from "./webhook.mjs";
import { runOrgList, runOrgView, runUserView } from "./org.mjs";
import { runSearchRepos, runSearchIssues, runSearchCode } from "./search.mjs";
import { runStatus } from "./status.mjs";
import { runBrowse } from "./browse.mjs";
import { runApi } from "./api.mjs";
import {
  runRepoList,
  runRepoView,
  runRepoFork,
  runRepoDelete,
  runRepoRename,
  runRepoEdit,
  runRepoArchive,
  runRepoSync,
  runRepoSyncNow,
  runRepoImport,
} from "./repo-manage.mjs";

const REPO_FLAGS = { valueFlags: ["--repo", "--api-url"], boolFlags: ["--json"] };

function withRepoFlags(extra) {
  return {
    valueFlags: [...REPO_FLAGS.valueFlags, ...(extra?.valueFlags ?? [])],
    boolFlags: [...REPO_FLAGS.boolFlags, ...(extra?.boolFlags ?? [])],
    repeatableFlags: extra?.repeatableFlags ?? [],
  };
}

function printResult(io, args, result, humanLine) {
  io.out(args.json ? JSON.stringify(result) : humanLine(result));
}

const ISSUE_HELP = `rit issue <command>

  list                           list issues (--state open|closed|all)
  create --title <t> [--body <t>]
  view <number>
  close <number>
  reopen <number>
  edit <number> [--title <t>] [--body <t>]
  comment <number> --body <text>`;

const CHANGE_HELP = `rit change <command>   (alias: rit pr)

  list                            list changes (--state open|closed|all)
  create --title <t> [--head <branch>] [--base <branch>] [--body <t>]
  view <number>
  checkout <number>
  diff <number>
  merge <number> [--squash|--rebase] [--delete-branch]
  close <number>
  comment <number> --body <text>
  review approve <number> [--body <text>]
  triage [--head <b>] [--base <b>]   agent-hook: drafts the title/body from
      [--no-labels] [--dry-run]      the real diff + risk flags (lockfile/
                                      env/migration/CI/no-tests/possible-
                                      secret) and auto-applies a label per
                                      flag -- run it right after \`rit
                                      push\`, no hand-written PR needed`;

async function runIssueCommand(rest, io) {
  const [sub, ...args] = rest;
  if (sub === "list") {
    const a = parseFlags(args, withRepoFlags({ valueFlags: ["--state", "--search"] }));
    return printResult(io, a, await runIssueList({ ...a, cwd: io.cwd }, io), (r) => (r.issues.length === 0 ? `No issues on ${r.owner}/${r.repo}.` : r.issues.map((i) => `#${i.number} [${i.state}] ${i.title}`).join("\n")));
  }
  if (sub === "create") {
    const a = parseFlags(args, withRepoFlags({ valueFlags: ["--title", "--body"] }));
    return printResult(io, a, await runIssueCreate({ ...a, cwd: io.cwd }, io), (r) => `Opened ${r.owner}/${r.repo}#${r.number} -> ${r.html_url}`);
  }
  if (sub === "view" || sub === "close" || sub === "reopen") {
    const a = parseFlags(args, withRepoFlags());
    const number = a._[0];
    if (!number) throw new CliError(`\`rit issue ${sub}\` needs a number: \`rit issue ${sub} <number>\``, { code: "invalid_argument" });
    const runner = sub === "view" ? runIssueView : sub === "close" ? runIssueClose : runIssueReopen;
    const result = await runner({ ...a, number, cwd: io.cwd }, io);
    return printResult(io, a, result, (r) => (sub === "view" ? `#${r.number} [${r.state}] ${r.title}\n${r.body ?? ""}\n${r.html_url}` : `#${r.number} is now ${r.state}.`));
  }
  if (sub === "edit") {
    const a = parseFlags(args, withRepoFlags({ valueFlags: ["--title", "--body"] }));
    const number = a._[0];
    if (!number) throw new CliError("`rit issue edit` needs a number: `rit issue edit <number> [--title <t>] [--body <t>]`", { code: "invalid_argument" });
    return printResult(io, a, await runIssueEdit({ ...a, number, cwd: io.cwd }, io), (r) => `Updated #${r.number}: ${r.title}`);
  }
  if (sub === "comment") {
    const a = parseFlags(args, withRepoFlags({ valueFlags: ["--body"] }));
    const number = a._[0];
    if (!number) throw new CliError("`rit issue comment` needs a number: `rit issue comment <number> --body <text>`", { code: "invalid_argument" });
    return printResult(io, a, await runIssueComment({ ...a, number, cwd: io.cwd }, io), (r) => `Commented on #${r.number} -> ${r.html_url}`);
  }
  io.out(ISSUE_HELP);
  return sub ? 1 : 0;
}

async function runChangeCommand(rest, io) {
  const [sub, ...args] = rest;
  if (sub === "list") {
    const a = parseFlags(args, withRepoFlags({ valueFlags: ["--state"] }));
    return printResult(io, a, await runChangeList({ ...a, cwd: io.cwd }, io), (r) => (r.changes.length === 0 ? `No changes on ${r.owner}/${r.repo}.` : r.changes.map((c) => `#${c.number} [${c.state}] ${c.title} (${c.head} -> ${c.base})`).join("\n")));
  }
  if (sub === "create") {
    const a = parseFlags(args, withRepoFlags({ valueFlags: ["--title", "--body", "--head", "--base"] }));
    return printResult(io, a, await runChangeCreate({ ...a, cwd: io.cwd }, io), (r) => `Opened ${r.owner}/${r.repo}#${r.number} (${r.head} -> ${r.base}) -> ${r.html_url}`);
  }
  if (sub === "view" || sub === "close") {
    const a = parseFlags(args, withRepoFlags());
    const number = a._[0];
    if (!number) throw new CliError(`\`rit change ${sub}\` needs a number: \`rit change ${sub} <number>\``, { code: "invalid_argument" });
    const result = await (sub === "view" ? runChangeView : runChangeClose)({ ...a, number, cwd: io.cwd }, io);
    return printResult(io, a, result, (r) => (sub === "view" ? `#${r.number} [${r.state}] ${r.title} (${r.head} -> ${r.base})\n${r.html_url}` : `#${r.number} is now ${r.state}.`));
  }
  if (sub === "checkout") {
    const a = parseFlags(args, withRepoFlags());
    const number = a._[0];
    if (!number) throw new CliError("`rit change checkout` needs a number: `rit change checkout <number>`", { code: "invalid_argument" });
    return printResult(io, a, await runChangeCheckout({ ...a, number, cwd: io.cwd }, io), (r) => `Checked out #${r.number} as ${r.branch}.`);
  }
  if (sub === "diff") {
    const a = parseFlags(args, withRepoFlags());
    const number = a._[0];
    if (!number) throw new CliError("`rit change diff` needs a number: `rit change diff <number>`", { code: "invalid_argument" });
    const result = await runChangeDiff({ ...a, number, cwd: io.cwd }, io);
    io.out(a.json ? JSON.stringify(result) : result.diff);
    return 0;
  }
  if (sub === "merge") {
    const a = parseFlags(args, withRepoFlags({ boolFlags: ["--squash", "--rebase", "--delete-branch"] }));
    const number = a._[0];
    if (!number) throw new CliError("`rit change merge` needs a number: `rit change merge <number>`", { code: "invalid_argument" });
    return printResult(io, a, await runChangeMerge({ ...a, number, cwd: io.cwd }, io), (r) => `Merged #${r.number} (${r.style}).`);
  }
  if (sub === "comment") {
    const a = parseFlags(args, withRepoFlags({ valueFlags: ["--body"] }));
    const number = a._[0];
    if (!number) throw new CliError("`rit change comment` needs a number: `rit change comment <number> --body <text>`", { code: "invalid_argument" });
    return printResult(io, a, await runChangeComment({ ...a, number, cwd: io.cwd }, io), (r) => `Commented on #${r.number} -> ${r.html_url}`);
  }
  if (sub === "review") {
    const [action, ...reviewArgs] = args;
    if (action !== "approve") throw new CliError(`unknown \`rit change review\` action "${action ?? ""}" (only "approve" exists)`, { code: "invalid_argument" });
    const a = parseFlags(reviewArgs, withRepoFlags({ valueFlags: ["--body"] }));
    const number = a._[0];
    if (!number) throw new CliError("`rit change review approve` needs a number: `rit change review approve <number>`", { code: "invalid_argument" });
    return printResult(io, a, await runChangeReviewApprove({ ...a, number, cwd: io.cwd }, io), (r) => `Approved #${r.number}.`);
  }
  if (sub === "request-review") {
    const a = parseFlags(args, withRepoFlags({}));
    const number = a._[0];
    if (!number) throw new CliError("`rit change request-review` needs a number: `rit change request-review <number>`", { code: "invalid_argument" });
    return printResult(io, a, await runRequestReview({ ...a, number, cwd: io.cwd }, io), (r) => `Labeled #${r.number} "${r.label}" -- ${r.html_url} (now visible in \`rit review-queue\`)`);
  }
  if (sub === "triage") {
    const a = parseFlags(args, withRepoFlags({ valueFlags: ["--head", "--base", "--title", "--body"], boolFlags: ["--no-labels", "--dry-run"] }));
    const result = await runChangeTriage({ ...a, cwd: io.cwd }, io);
    return printResult(io, a, result, (r) => {
      if (r.dryRun) {
        const flagLines = r.flags.length ? r.flags.map((f) => `  - ${f.code}`).join("\n") : "  (none)";
        return `Dry run -- ${r.fileCount} file(s), +${r.additions} -${r.deletions}, ${r.head} -> ${r.base}\n\nTitle: ${r.title}\n\nRisk flags:\n${flagLines}\n\n${r.body}`;
      }
      const labelNote = r.appliedLabels.length ? ` (labels: ${r.appliedLabels.join(", ")})` : r.labelsSkipped ? ` (labels skipped: ${r.labelsSkipped})` : "";
      return `Opened ${r.owner}/${r.repo}#${r.number} (${r.head} -> ${r.base}) -> ${r.html_url}${labelNote}`;
    });
  }
  io.out(CHANGE_HELP);
  return sub ? 1 : 0;
}

async function runReleaseCommand(rest, io) {
  const [sub, ...args] = rest;
  if (sub === "list") {
    const a = parseFlags(args, withRepoFlags());
    return printResult(io, a, await runReleaseList({ ...a, cwd: io.cwd }, io), (r) => (r.releases.length === 0 ? `No releases on ${r.owner}/${r.repo}.` : r.releases.map((rel) => `${rel.tag}${rel.draft ? " (draft)" : ""}${rel.prerelease ? " (prerelease)" : ""} -- ${rel.name}`).join("\n")));
  }
  if (sub === "view") {
    const a = parseFlags(args, withRepoFlags());
    const tag = a._[0];
    if (!tag) throw new CliError("`rit release view` needs a tag: `rit release view <tag>`", { code: "invalid_argument" });
    return printResult(io, a, await runReleaseView({ ...a, tag, cwd: io.cwd }, io), (r) => `${r.tag} -- ${r.name}\n${r.body ?? ""}\nAssets: ${r.assets.join(", ") || "none"}\n${r.html_url}`);
  }
  if (sub === "delete") {
    const a = parseFlags(args, withRepoFlags());
    const tag = a._[0];
    if (!tag) throw new CliError("`rit release delete` needs a tag: `rit release delete <tag>`", { code: "invalid_argument" });
    return printResult(io, a, await runReleaseDelete({ ...a, tag, cwd: io.cwd }, io), (r) => `Deleted release ${r.tag}.`);
  }
  if (sub === "create") {
    const a = parseFlags(args, withRepoFlags({ valueFlags: ["--title", "--notes"], boolFlags: ["--draft", "--prerelease"], repeatableFlags: ["--asset"] }));
    const tag = a._[0];
    const result = await runReleaseCreate({ ...a, tag, assets: a.asset, cwd: io.cwd }, io);
    return printResult(io, a, result, (r) => `Released ${r.tag} -> ${r.html_url}${r.assets.length ? `\nUploaded: ${r.assets.join(", ")}` : ""}`);
  }
  io.out("rit release list|create|view|delete");
  return sub ? 1 : 0;
}

async function runBranchCommand(rest, io) {
  const [sub, ...args] = rest;
  if (sub === "list") {
    const a = parseFlags(args, withRepoFlags());
    return printResult(io, a, await runBranchList({ ...a, cwd: io.cwd }, io), (r) => r.branches.map((b) => `${b.name}${b.protected ? " (protected)" : ""}`).join("\n"));
  }
  if (sub === "delete") {
    const a = parseFlags(args, withRepoFlags({ valueFlags: ["--reason"] }));
    const name = a._[0];
    if (!name) throw new CliError("`rit branch delete` needs a name: `rit branch delete <name>`", { code: "invalid_argument" });
    return printResult(io, a, await runBranchDelete({ ...a, name, cwd: io.cwd }, io), (r) =>
      r.held ? `Held for human approval: ${r.approval.html_url} (approve with \`rit push approve ${r.approval.id}\`, deny with \`rit push deny ${r.approval.id}\`).` : `Deleted branch ${r.branch}.`
    );
  }
  if (sub === "protect") {
    const a = parseFlags(args, withRepoFlags({ valueFlags: ["--required-approvals"], boolFlags: ["--allow-push", "--allow-force-push"] }));
    const name = a._[0];
    if (!name) throw new CliError("`rit branch protect` needs a name/pattern: `rit branch protect <name>`", { code: "invalid_argument" });
    return printResult(io, a, await runBranchProtect({ ...a, name, cwd: io.cwd }, io), (r) => `Protected ${r.rule} (required approvals: ${r.required_approvals}).`);
  }
  io.out("rit branch list|delete|protect");
  return sub ? 1 : 0;
}

async function runLabelCommand(rest, io) {
  const [sub, ...args] = rest;
  if (sub === "list") {
    const a = parseFlags(args, withRepoFlags());
    return printResult(io, a, await runLabelList({ ...a, cwd: io.cwd }, io), (r) => r.labels.map((l) => `${l.name} (#${l.color})${l.description ? ` -- ${l.description}` : ""}`).join("\n"));
  }
  if (sub === "create") {
    const a = parseFlags(args, withRepoFlags({ valueFlags: ["--color", "--description"] }));
    const name = a._[0];
    return printResult(io, a, await runLabelCreate({ ...a, name, cwd: io.cwd }, io), (r) => `Created label ${r.name}.`);
  }
  io.out("rit label list|create");
  return sub ? 1 : 0;
}

async function runMilestoneCommand(rest, io) {
  const [sub, ...args] = rest;
  if (sub === "list") {
    const a = parseFlags(args, withRepoFlags());
    return printResult(io, a, await runMilestoneList({ ...a, cwd: io.cwd }, io), (r) => r.milestones.map((m) => `${m.title} [${m.state}]${m.due_on ? ` due ${m.due_on}` : ""}`).join("\n"));
  }
  if (sub === "create") {
    const a = parseFlags(args, withRepoFlags({ valueFlags: ["--description", "--due"] }));
    const title = a._[0];
    return printResult(io, a, await runMilestoneCreate({ ...a, title, cwd: io.cwd }, io), (r) => `Created milestone ${r.title}.`);
  }
  io.out("rit milestone list|create");
  return sub ? 1 : 0;
}

async function runKeyCommand(rest, io) {
  const [sub, ...args] = rest;
  if (sub === "list") {
    const a = parseFlags(args, { boolFlags: ["--json"], valueFlags: ["--api-url"] });
    return printResult(io, a, await runKeyList(a, io), (r) => (r.keys.length === 0 ? "No keys." : r.keys.map((k) => `${k.title} ${k.fingerprint}${k.read_only ? " (read-only)" : ""}`).join("\n")));
  }
  if (sub === "add") {
    const a = parseFlags(args, { boolFlags: ["--json", "--read-only"], valueFlags: ["--api-url"] });
    const [title, key] = a._;
    return printResult(io, a, await runKeyAdd({ ...a, title, key }, io), (r) => `Added key ${r.title} (${r.fingerprint}).`);
  }
  io.out("rit key list|add <title> <key-or-path> [--read-only]");
  return sub ? 1 : 0;
}

async function runSecretCommand(rest, io) {
  const [sub, ...args] = rest;
  if (sub === "list") {
    const a = parseFlags(args, withRepoFlags());
    return printResult(io, a, await runSecretList({ ...a, cwd: io.cwd }, io), (r) => (r.secrets.length === 0 ? `No secrets on ${r.owner}/${r.repo}.` : r.secrets.join("\n")));
  }
  if (sub === "set") {
    const a = parseFlags(args, withRepoFlags());
    const [name, value] = a._;
    return printResult(io, a, await runSecretSet({ ...a, name, value, cwd: io.cwd }, io), (r) => `Set secret ${r.name} on ${r.owner}/${r.repo}.`);
  }
  io.out("rit secret list|set <NAME> <value>");
  return sub ? 1 : 0;
}

async function runWebhookCommand(rest, io) {
  const [sub, ...args] = rest;
  if (sub === "list") {
    const a = parseFlags(args, withRepoFlags());
    return printResult(io, a, await runWebhookList({ ...a, cwd: io.cwd }, io), (r) => (r.webhooks.length === 0 ? `No webhooks on ${r.owner}/${r.repo}.` : r.webhooks.map((h) => `#${h.id} ${h.url} [${(h.events ?? []).join(",")}]${h.active ? "" : " (inactive)"}`).join("\n")));
  }
  if (sub === "create") {
    const a = parseFlags(args, withRepoFlags({ valueFlags: ["--url", "--events", "--secret"] }));
    return printResult(io, a, await runWebhookCreate({ ...a, cwd: io.cwd }, io), (r) => `Created webhook #${r.id} on ${r.owner}/${r.repo} for [${r.events.join(",")}].`);
  }
  io.out("rit webhook list|create --url <url> [--events a,b] [--secret <text>]");
  return sub ? 1 : 0;
}

async function runOrgCommand(rest, io) {
  const [sub, ...args] = rest;
  if (sub === "list") {
    const a = parseFlags(args, { boolFlags: ["--json"] });
    return printResult(io, a, await runOrgList(a, io), (r) => (r.orgs.length === 0 ? "No organizations." : r.orgs.map((o) => o.name).join("\n")));
  }
  if (sub === "view") {
    const a = parseFlags(args, { boolFlags: ["--json"], valueFlags: ["--api-url"] });
    const name = a._[0];
    return printResult(io, a, await runOrgView({ ...a, name }, io), (r) => `${r.name}${r.description ? ` -- ${r.description}` : ""}\n${r.html_url}`);
  }
  io.out("rit org list|view <org>");
  return sub ? 1 : 0;
}

async function runUserCommand(rest, io) {
  const [sub, ...args] = rest;
  if (sub === "view") {
    const a = parseFlags(args, { boolFlags: ["--json"], valueFlags: ["--api-url"] });
    const name = a._[0];
    return printResult(io, a, await runUserView({ ...a, name }, io), (r) => `${r.login}${r.full_name ? ` (${r.full_name})` : ""}\n${r.html_url}`);
  }
  io.out("rit user view <username>");
  return sub ? 1 : 0;
}

async function runSearchCommand(rest, io) {
  const [sub, ...args] = rest;
  if (sub === "repos") {
    const a = parseFlags(args, { boolFlags: ["--json"], valueFlags: ["--api-url", "--limit"] });
    const query = a._[0];
    return printResult(io, a, await runSearchRepos({ ...a, query }, io), (r) => (r.repos.length === 0 ? "No repos found." : r.repos.map((x) => `${x.full_name} (${x.stars} stars) -- ${x.html_url}`).join("\n")));
  }
  if (sub === "issues") {
    const a = parseFlags(args, { boolFlags: ["--json"], valueFlags: ["--api-url", "--limit", "--type", "--owner"] });
    const query = a._[0];
    return printResult(io, a, await runSearchIssues({ ...a, query }, io), (r) => (r.issues.length === 0 ? "No issues found." : r.issues.map((x) => `${x.repository}#${x.number} ${x.title}`).join("\n")));
  }
  if (sub === "code") {
    const a = parseFlags(args, { boolFlags: ["--json"], valueFlags: ["--api-url", "--limit", "--repo", "--lang", "--page"] });
    const query = a._.join(" ");
    return printResult(io, a, await runSearchCode({ ...a, query }, io), (r) => (r.hits.length === 0
      ? `No matches in ${r.reposSearched} repo(s).`
      : `${r.hits.map((h) => `${h.repo}:${h.path}:${h.line}: ${h.text.trim()}`).join("\n")}${r.reposCapped ? "\n(searched your most recently updated repos only; add --repo owner/name to search one repo)" : ""}${r.hasMore ? `\n(more results: --page ${Number(r.page) + 1})` : ""}`));
  }
  io.out("rit search repos|issues|code <query>");
  return sub ? 1 : 0;
}

async function runBrowseCommand(rest, io) {
  const [first, second] = rest;
  const isSubKind = first === "issue" || first === "change" || first === "pr";
  const args = isSubKind ? rest.slice(2) : rest.slice(1);
  const a = parseFlags(args, withRepoFlags({ boolFlags: ["--print-url"] }));
  const result = await runBrowse({ ...a, kind: isSubKind ? first : undefined, number: isSubKind ? second : undefined, cwd: io.cwd }, io);
  io.out(a.json ? JSON.stringify(result) : result.url);
  return 0;
}

async function runStatusCommand(rest, io) {
  const a = parseFlags(rest, { boolFlags: ["--json"], valueFlags: ["--api-url"] });
  const result = await runStatus(a, io);
  if (a.json) {
    io.out(JSON.stringify(result));
    return 0;
  }
  const section = (title, items, line) => [`${title}:`, ...(items.length === 0 ? ["  (none)"] : items.map((i) => `  ${line(i)}`))].join("\n");
  io.out(
    [
      section("Assigned issues", result.assignedIssues, (i) => `${i.repository}#${i.number} ${i.title}`),
      section("Your open changes", result.createdChanges, (i) => `${i.repository}#${i.number} ${i.title}`),
      section("Review requested", result.reviewRequested, (i) => `${i.repository}#${i.number} ${i.title}`),
    ].join("\n")
  );
  return 0;
}

async function runApiCommand(rest, io) {
  const a = parseFlags(rest, { valueFlags: ["--method", "--input", "--api-url"], repeatableFlags: ["--field"] });
  const path = a._[0];
  const result = await runApi({ ...a, path, fields: a.field ?? [] }, io);
  try {
    io.out(JSON.stringify(JSON.parse(result.text), null, 2));
  } catch {
    io.out(result.text);
  }
  return 0;
}

const REPO_COMMAND_HELP = `rit repo <command>

  list [owner]
  view <owner/repo|repo>
  fork <owner/repo>
  delete <owner/repo> --confirm
  rename <owner/repo> <new-name>
  edit <owner/repo> [--description <t>] [--private|--public]
  archive <owner/repo> [--unarchive]
  sync <git-url> [--name <name>] [--private]        create a pull mirror
  sync-now <owner/repo>                              pull a mirror now
  import <git-url> [--name <name>] [--private]       one-time copy`;

/** Everything under `rit repo` besides `create` (handled in src/cli.mjs
 * alongside the original `clone`/`push`/`create`). Returns `null` if
 * `subcommand` isn't one of these, so the caller can fall through. */
export async function runRepoWorkCommand(subcommand, rest, io) {
  if (subcommand === "list") {
    const a = parseFlags(rest, { boolFlags: ["--json"], valueFlags: ["--api-url"] });
    return printResult(io, a, await runRepoList({ ...a, owner: a._[0] }, io), (r) => (r.repos.length === 0 ? "No repos." : r.repos.map((x) => x.full_name).join("\n")));
  }
  if (subcommand === "view") {
    const a = parseFlags(rest, { boolFlags: ["--json"], valueFlags: ["--api-url"] });
    return printResult(io, a, await runRepoView({ ...a, name: a._[0] }, io), (r) => `${r.owner}/${r.repo}${r.private ? " (private)" : ""}\n${r.description ?? ""}\n${r.html_url}`);
  }
  if (subcommand === "fork") {
    const a = parseFlags(rest, { boolFlags: ["--json"], valueFlags: ["--api-url"] });
    return printResult(io, a, await runRepoFork({ ...a, name: a._[0] }, io), (r) => `Forked ${r.owner}/${r.repo} -> ${r.html_url}`);
  }
  if (subcommand === "delete") {
    const a = parseFlags(rest, { boolFlags: ["--json", "--confirm"], valueFlags: ["--api-url"] });
    return printResult(io, a, await runRepoDelete({ ...a, name: a._[0] }, io), (r) => `Deleted ${r.owner}/${r.repo}.`);
  }
  if (subcommand === "rename") {
    const a = parseFlags(rest, { boolFlags: ["--json"], valueFlags: ["--api-url"] });
    return printResult(io, a, await runRepoRename({ ...a, name: a._[0], newName: a._[1] }, io), (r) => `Renamed to ${r.owner}/${r.repo}.`);
  }
  if (subcommand === "edit") {
    const a = parseFlags(rest, { boolFlags: ["--json", "--private", "--public"], valueFlags: ["--api-url", "--description"] });
    return printResult(io, a, await runRepoEdit({ ...a, name: a._[0] }, io), (r) => `Updated ${r.owner}/${r.repo}.`);
  }
  if (subcommand === "archive") {
    const a = parseFlags(rest, { boolFlags: ["--json", "--unarchive"], valueFlags: ["--api-url"] });
    return printResult(io, a, await runRepoArchive({ ...a, name: a._[0] }, io), (r) => `${r.archived ? "Archived" : "Unarchived"} ${r.owner}/${r.repo}.`);
  }
  if (subcommand === "sync") {
    const a = parseFlags(rest, { boolFlags: ["--json", "--private"], valueFlags: ["--api-url", "--name"] });
    return printResult(io, a, await runRepoSync({ ...a, url: a._[0] }, io), (r) => `Mirroring ${r.source} -> ${r.owner}/${r.repo}.`);
  }
  if (subcommand === "sync-now") {
    const a = parseFlags(rest, { boolFlags: ["--json"], valueFlags: ["--api-url"] });
    return printResult(io, a, await runRepoSyncNow({ ...a, name: a._[0] }, io), (r) => `Synced ${r.owner}/${r.repo}.`);
  }
  if (subcommand === "import") {
    const a = parseFlags(rest, { boolFlags: ["--json", "--private"], valueFlags: ["--api-url", "--name"] });
    return printResult(io, a, await runRepoImport({ ...a, url: a._[0] }, io), (r) => `Imported ${r.source} -> ${r.owner}/${r.repo}.`);
  }
  if (subcommand === undefined || subcommand === "help") {
    io.out(REPO_COMMAND_HELP);
    return 0;
  }
  return null;
}

const WORK_COMMANDS = {
  issue: runIssueCommand,
  change: runChangeCommand,
  pr: runChangeCommand,
  release: runReleaseCommand,
  branch: runBranchCommand,
  label: runLabelCommand,
  milestone: runMilestoneCommand,
  key: runKeyCommand,
  secret: runSecretCommand,
  webhook: runWebhookCommand,
  org: runOrgCommand,
  user: runUserCommand,
  search: runSearchCommand,
  browse: runBrowseCommand,
  status: runStatusCommand,
  api: runApiCommand,
};

/** Dispatches every gh-parity command that isn't part of the original
 * init/login/clone/push surface. Returns `null` (not a number) when
 * `command` doesn't match anything here, so `src/cli.mjs`'s `main()` can
 * fall through to printing USAGE. */
export async function runWorkCommand(command, rest, io) {
  const handler = WORK_COMMANDS[command];
  if (!handler) return null;
  return handler(rest, io);
}
