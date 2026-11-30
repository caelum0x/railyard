// `rit release create/list/view/delete` (+ asset upload on create), against
// `/api/v1/repos/{owner}/{repo}/releases`. view/delete take the tag name
// directly (Rithub's own `/releases/tags/{tag}` route) so callers never have to
// resolve a numeric release id first.
import { readFileSync } from "node:fs";
import { basename } from "node:path";
import { CliError } from "./init.mjs";
import { resolveRepoArg, requireSession } from "./repo-arg.mjs";
import { apiCall, buildQuery, uploadAsset } from "./http.mjs";

function releasesPath(r, suffix = "") {
  return `/api/v1/repos/${encodeURIComponent(r.owner)}/${encodeURIComponent(r.repo)}/releases${suffix}`;
}

export async function runReleaseList(options, io) {
  const r = resolveRepoArg(io, options);
  const { status, body } = await apiCall(io, r.apiUrl, releasesPath(r) + buildQuery({ page: options.page, limit: options.limit ?? 30 }), { method: "GET" }, r.session?.token);
  if (status !== 200) throw new CliError(`could not list releases on ${r.owner}/${r.repo} (HTTP ${status}): ${body?.message ?? "unknown error"}`, { code: "network_error" });
  return { owner: r.owner, repo: r.repo, releases: (body ?? []).map((rel) => ({ tag: rel.tag_name, name: rel.name, draft: rel.draft, prerelease: rel.prerelease, html_url: rel.html_url })) };
}

export async function runReleaseView(options, io) {
  const r = resolveRepoArg(io, options);
  const { status, body } = await apiCall(io, r.apiUrl, releasesPath(r, `/tags/${encodeURIComponent(options.tag)}`), { method: "GET" }, r.session?.token);
  if (status !== 200) throw new CliError(`release ${options.tag} not found on ${r.owner}/${r.repo} (HTTP ${status})`, { code: "not_found" });
  return { owner: r.owner, repo: r.repo, tag: body.tag_name, name: body.name, body: body.body, html_url: body.html_url, assets: (body.assets ?? []).map((a) => a.name) };
}

export async function runReleaseDelete(options, io) {
  const r = resolveRepoArg(io, options);
  requireSession(r);
  const { status, body } = await apiCall(io, r.apiUrl, releasesPath(r, `/tags/${encodeURIComponent(options.tag)}`), { method: "DELETE" }, r.session.token);
  if (status !== 204 && status !== 200) throw new CliError(`could not delete release ${options.tag} (HTTP ${status}): ${body?.message ?? "unknown error"}`, { code: "delete_failed" });
  return { owner: r.owner, repo: r.repo, tag: options.tag, deleted: true };
}

/** `rit release create <tag> [--title <t>] [--notes <text>] [--draft]
 * [--prerelease] [--asset <path>...]`: one or more `--asset` files are
 * uploaded after the release itself is created, same order `gh release
 * create` does it in. */
export async function runReleaseCreate(options, io) {
  const r = resolveRepoArg(io, options);
  requireSession(r);
  if (!options.tag) throw new CliError("`rit release create` needs a tag: `rit release create <tag>`", { code: "invalid_argument" });
  const { status, body } = await apiCall(
    io,
    r.apiUrl,
    releasesPath(r),
    { method: "POST", body: JSON.stringify({ tag_name: options.tag, name: options.title ?? options.tag, body: options.notes ?? "", draft: !!options.draft, prerelease: !!options.prerelease }) },
    r.session.token
  );
  if (status !== 201) throw new CliError(`could not create release ${options.tag} (HTTP ${status}): ${body?.message ?? "unknown error"}`, { code: "create_failed" });

  const assetPaths = options.assets ?? [];
  const uploaded = [];
  for (const assetPath of assetPaths) {
    const fileName = basename(assetPath);
    let fileBuffer;
    try {
      fileBuffer = readFileSync(assetPath);
    } catch (err) {
      throw new CliError(`could not read asset file ${assetPath}: ${err.message}`, { code: "invalid_argument" });
    }
    const uploadResult = await uploadAsset(io, r.apiUrl, releasesPath(r, `/${body.id}/assets`), r.session.token, fileBuffer, fileName);
    if (uploadResult.status !== 201) throw new CliError(`release ${options.tag} was created, but uploading ${fileName} failed (HTTP ${uploadResult.status}): ${uploadResult.body?.message ?? "unknown error"}`, { code: "upload_failed" });
    uploaded.push(fileName);
  }

  return { owner: r.owner, repo: r.repo, tag: options.tag, html_url: body.html_url, assets: uploaded };
}
