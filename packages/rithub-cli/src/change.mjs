// `rit change` -- Rithub's name for what GitHub calls a pull request (`pr`
// stays as an alias everywhere in the CLI and its help text, never in
// output copy). create/list/view/checkout/merge/close/comment/diff/review
// approve, against `/api/v1/repos/{owner}/{repo}/pulls`. Issue comments and
// PR comments share one Rithub endpoint (`/issues/{index}/comments`), so
// `change comment` reuses `issue.mjs`'s path builder rather than duplicating it.
import { CliError, currentBranch } from "./init.mjs";
import { gitAuthedArgs } from "./repo.mjs";
import { resolveRepoArg, requireSession } from "./repo-arg.mjs";
import { apiCall, apiCallRaw, buildQuery } from "./http.mjs";

export function pullsPath(r, suffix = "") {
  return `/api/v1/repos/${encodeURIComponent(r.owner)}/${encodeURIComponent(r.repo)}/pulls${suffix}`;
}

export async function runChangeList(options, io) {
  const r = resolveRepoArg(io, options);
  const path = pullsPath(r) + buildQuery({ state: options.state ?? "open", page: options.page, limit: options.limit ?? 30 });
  const { status, body } = await apiCall(io, r.apiUrl, path, { method: "GET" }, r.session?.token);
  if (status !== 200) throw new CliError(`could not list changes on ${r.owner}/${r.repo} (HTTP ${status}): ${body?.message ?? "unknown error"}`, { code: "network_error" });
  return { owner: r.owner, repo: r.repo, changes: (body ?? []).map((p) => ({ number: p.number, title: p.title, state: p.state, head: p.head?.ref, base: p.base?.ref, html_url: p.html_url })) };
}

export async function runChangeView(options, io) {
  const r = resolveRepoArg(io, options);
  const { status, body } = await apiCall(io, r.apiUrl, pullsPath(r, `/${options.number}`), { method: "GET" }, r.session?.token);
  if (status !== 200) throw new CliError(`change #${options.number} not found on ${r.owner}/${r.repo} (HTTP ${status})`, { code: "not_found" });
  return { owner: r.owner, repo: r.repo, number: body.number, title: body.title, state: body.state, head: body.head?.ref, base: body.base?.ref, mergeable: body.mergeable, html_url: body.html_url };
}

export async function runChangeCreate(options, io) {
  const r = resolveRepoArg(io, options);
  requireSession(r);
  if (!options.title) throw new CliError("`rit change create` needs --title <text>", { code: "invalid_argument" });
  const head = options.head ?? currentBranch(io, options.cwd ?? io.cwd);
  let base = options.base;
  if (!base) {
    const view = await apiCall(io, r.apiUrl, `/api/v1/repos/${encodeURIComponent(r.owner)}/${encodeURIComponent(r.repo)}`, { method: "GET" }, r.session.token);
    base = view.body?.default_branch ?? "main";
  }
  const { status, body } = await apiCall(
    io,
    r.apiUrl,
    pullsPath(r),
    { method: "POST", body: JSON.stringify({ title: options.title, body: options.body ?? "", head, base }) },
    r.session.token
  );
  if (status !== 201) throw new CliError(`could not open a change from ${head} into ${base} (HTTP ${status}): ${body?.message ?? "unknown error"}`, { code: "create_failed" });
  return { owner: r.owner, repo: r.repo, number: body.number, head, base, html_url: body.html_url };
}

export async function runChangeClose(options, io) {
  const r = resolveRepoArg(io, options);
  requireSession(r);
  const { status, body } = await apiCall(io, r.apiUrl, pullsPath(r, `/${options.number}`), { method: "PATCH", body: JSON.stringify({ state: "closed" }) }, r.session.token);
  if (status !== 200) throw new CliError(`could not close change #${options.number} (HTTP ${status}): ${body?.message ?? "unknown error"}`, { code: "update_failed" });
  return { owner: r.owner, repo: r.repo, number: options.number, state: body.state };
}

export async function runChangeMerge(options, io) {
  const r = resolveRepoArg(io, options);
  requireSession(r);
  const style = options.squash ? "squash" : options.rebase ? "rebase" : "merge";
  const { status, body } = await apiCall(
    io,
    r.apiUrl,
    pullsPath(r, `/${options.number}/merge`),
    { method: "POST", body: JSON.stringify({ Do: style, delete_branch_after_merge: !!options.deleteBranch }) },
    r.session.token
  );
  if (status !== 200) throw new CliError(`could not merge change #${options.number} (HTTP ${status}): ${body?.message ?? "unknown error"}`, { code: "merge_failed" });
  return { owner: r.owner, repo: r.repo, number: options.number, merged: true, style };
}

export async function runChangeComment(options, io) {
  const r = resolveRepoArg(io, options);
  requireSession(r);
  if (!options.body) throw new CliError("`rit change comment` needs --body <text>", { code: "invalid_argument" });
  const { status, body } = await apiCall(
    io,
    r.apiUrl,
    `/api/v1/repos/${encodeURIComponent(r.owner)}/${encodeURIComponent(r.repo)}/issues/${options.number}/comments`,
    { method: "POST", body: JSON.stringify({ body: options.body }) },
    r.session.token
  );
  if (status !== 201) throw new CliError(`could not comment on change #${options.number} (HTTP ${status}): ${body?.message ?? "unknown error"}`, { code: "create_failed" });
  return { owner: r.owner, repo: r.repo, number: options.number, id: body.id, html_url: body.html_url };
}

export async function runChangeDiff(options, io) {
  const r = resolveRepoArg(io, options);
  const { status, text } = await apiCallRaw(io, r.apiUrl, pullsPath(r, `/${options.number}.diff`), { method: "GET" }, r.session?.token);
  if (status !== 200) throw new CliError(`could not get the diff for change #${options.number} (HTTP ${status})`, { code: "network_error" });
  return { owner: r.owner, repo: r.repo, number: options.number, diff: text };
}

export async function runChangeReviewApprove(options, io) {
  const r = resolveRepoArg(io, options);
  requireSession(r);
  const { status, body } = await apiCall(
    io,
    r.apiUrl,
    pullsPath(r, `/${options.number}/reviews`),
    { method: "POST", body: JSON.stringify({ event: "APPROVED", body: options.body ?? "" }) },
    r.session.token
  );
  if (status !== 200) throw new CliError(`could not approve change #${options.number} (HTTP ${status}): ${body?.message ?? "unknown error"}`, { code: "create_failed" });
  return { owner: r.owner, repo: r.repo, number: options.number, approved: true };
}

/** `rit change checkout <number>`: fetches the change's head via Rithub's
 * GitHub-style `refs/pull/<number>/head` ref (Rithub mirrors that
 * convention) into a local `rit-change-<number>` branch and switches to
 * it -- no fork/clone juggling needed even for a change opened from a
 * fork. */
export async function runChangeCheckout(options, io) {
  const r = resolveRepoArg(io, options);
  const cwd = options.cwd ?? io.cwd;
  const view = await apiCall(io, r.apiUrl, pullsPath(r, `/${options.number}`), { method: "GET" }, r.session?.token);
  if (view.status !== 200) throw new CliError(`change #${options.number} not found on ${r.owner}/${r.repo} (HTTP ${view.status})`, { code: "not_found" });

  const cloneUrl = view.body.base?.repo?.clone_url ?? `${r.apiUrl}/${r.owner}/${r.repo}.git`;
  const localBranch = `rit-change-${options.number}`;
  const fetchArgs = gitAuthedArgs(r.session?.token, ["fetch", cloneUrl, `refs/pull/${options.number}/head:${localBranch}`]);
  const fetchResult = io.run("git", fetchArgs, cwd);
  if (!fetchResult.ok) {
    // Force-update the local branch ref if it already exists from a previous checkout of the same change.
    const retry = io.run("git", gitAuthedArgs(r.session?.token, ["fetch", cloneUrl, `+refs/pull/${options.number}/head:${localBranch}`]), cwd);
    if (!retry.ok) throw new CliError(`git fetch failed: ${retry.output.slice(-500)}`, { code: "git_failed" });
  }
  const checkoutResult = io.run("git", ["checkout", localBranch], cwd);
  if (!checkoutResult.ok) throw new CliError(`git checkout failed: ${checkoutResult.output.slice(-500)}`, { code: "git_failed" });
  return { owner: r.owner, repo: r.repo, number: options.number, branch: localBranch };
}
