// `rit change request-review <number>` + `rit review-queue` -- plans/
// railyard.md "IDEAS 2026-12-04" idea 10 (score 1.28, "need a human to
// review ai pull request fast"). Not a payment marketplace (out of
// scope for one pass, and the owner's standing rule is no new payment
// flows without a real reason) -- the actual connective tissue a
// marketplace needs underneath: a flagged Change gets a real, visible
// "needs a human now" signal, and `rit review-queue` is the feed any
// available reviewer, on any repo they can read, can browse and pick up
// from. Built entirely from 2 REST routes the engine already has:
// `POST .../issues/{index}/labels` (apply a label to one Change) and the
// already-public `GET /repos/issues/search?labels=...` (the one real
// cross-repo query this needs -- it is NOT scoped to a single repo,
// which is exactly what a "marketplace feed across everyone's flagged
// Changes" requires).
import { CliError } from "./init.mjs";
import { resolveRepoArg, requireSession } from "./repo-arg.mjs";
import { resolveSession } from "./config.mjs";
import { apiCall } from "./http.mjs";

export const REVIEW_LABEL_NAME = "needs-human-review";
const REVIEW_LABEL_COLOR = "d93f0b"; // a warm, attention color -- distinct from risk.mjs's own risk-label palette so the two chip families read as different KINDS of flag at a glance.
const REVIEW_LABEL_DESCRIPTION = "Requested via `rit change request-review` -- a human reviewer is wanted fast.";

function repoPath(r, suffix = "") {
  return `/api/v1/repos/${encodeURIComponent(r.owner)}/${encodeURIComponent(r.repo)}${suffix}`;
}

/** Finds the repo's `needs-human-review` label id, creating it if this is
 * the first time anyone has asked on this repo (same create-or-fetch
 * race handling as triage.mjs's `ensureLabelIds`, scoped to this one
 * label). */
async function ensureReviewLabelId(io, r) {
  const list = await apiCall(io, r.apiUrl, repoPath(r, "/labels") + "?limit=100", { method: "GET" }, r.session.token);
  if (list.status === 200 && Array.isArray(list.body)) {
    const existing = list.body.find((l) => l.name === REVIEW_LABEL_NAME);
    if (existing) return existing.id;
  }
  const created = await apiCall(
    io,
    r.apiUrl,
    repoPath(r, "/labels"),
    { method: "POST", body: JSON.stringify({ name: REVIEW_LABEL_NAME, color: REVIEW_LABEL_COLOR, description: REVIEW_LABEL_DESCRIPTION }) },
    r.session.token
  );
  if (created.status === 201) return created.body.id;
  if (created.status === 422) {
    // Lost a create race -- re-fetch once rather than failing outright.
    const retry = await apiCall(io, r.apiUrl, repoPath(r, "/labels") + "?limit=100", { method: "GET" }, r.session.token);
    const found = Array.isArray(retry.body) ? retry.body.find((l) => l.name === REVIEW_LABEL_NAME) : null;
    if (found) return found.id;
  }
  throw new CliError(`could not create or find the "${REVIEW_LABEL_NAME}" label (HTTP ${created.status}): ${created.body?.message ?? "unknown error"}`, { code: "create_failed" });
}

/** `rit change request-review <number>`: labels the Change so it shows up
 * in `rit review-queue` for anyone with read access to this repo. */
export async function runRequestReview(options, io) {
  const r = resolveRepoArg(io, options);
  requireSession(r);
  const number = Number(options.number);
  if (!Number.isInteger(number) || number <= 0) {
    throw new CliError("`rit change request-review` needs a real Change/issue number: `rit change request-review <number>`", { code: "invalid_argument" });
  }
  const labelId = await ensureReviewLabelId(io, r);
  const applied = await apiCall(io, r.apiUrl, repoPath(r, `/issues/${number}/labels`), { method: "POST", body: JSON.stringify({ labels: [labelId] }) }, r.session.token);
  if (applied.status !== 200 && applied.status !== 201) {
    throw new CliError(`could not label #${number} (HTTP ${applied.status}): ${applied.body?.message ?? "unknown error"}`, { code: "label_failed" });
  }
  return { owner: r.owner, repo: r.repo, number, label: REVIEW_LABEL_NAME, html_url: `${r.apiUrl}/${r.owner}/${r.repo}/pulls/${number}` };
}

/** `rit review-queue [--limit <n>]`: the feed -- every OPEN pull request,
 * across every repo the signed-in token can read, carrying the
 * `needs-human-review` label. Cross-repo by design (the one real search
 * route the engine has that isn't scoped to a single repo); a reviewer
 * picks whichever one they can actually help with. */
export async function runReviewQueue(options, io) {
  const session = resolveSession(io, { apiUrl: options.apiUrl });
  if (!session) throw new CliError("not logged in -- run `rit login` first", { code: "not_logged_in" });
  const limit = Number.isInteger(options.limit) && options.limit > 0 ? options.limit : 20;
  const path = `/api/v1/repos/issues/search?labels=${encodeURIComponent(REVIEW_LABEL_NAME)}&type=pulls&state=open&limit=${limit}`;
  const { status, body } = await apiCall(io, session.apiUrl, path, { method: "GET" }, session.token);
  if (status !== 200) throw new CliError(`could not read the review queue (HTTP ${status}): ${body?.message ?? "unknown error"}`, { code: "network_error" });
  const items = Array.isArray(body) ? body : body?.data || [];
  return {
    items: items.map((item) => ({
      number: item.number,
      title: item.title,
      repo: item.repository?.full_name || null,
      html_url: item.html_url,
      created_at: item.created_at,
      author: item.user?.login || null,
    })),
  };
}
