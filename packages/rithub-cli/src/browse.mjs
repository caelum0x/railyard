// `rit browse [issue|change <number>] [--print-url]`: opens the repo, an
// issue, or a change in the default browser. `--print-url` (or no display
// at all, e.g. over SSH/in an agent sandbox) just prints the URL instead of
// trying to launch anything.
import { CliError } from "./init.mjs";
import { resolveRepoArg } from "./repo-arg.mjs";

export async function runBrowse(options, io) {
  const r = resolveRepoArg(io, options);
  const base = `${r.apiUrl}/${r.owner}/${r.repo}`;
  let url = base;
  if (options.kind === "issue") {
    if (!options.number) throw new CliError("`rit browse issue` needs a number: `rit browse issue <number>`", { code: "invalid_argument" });
    url = `${base}/issues/${options.number}`;
  } else if (options.kind === "change" || options.kind === "pr") {
    if (!options.number) throw new CliError("`rit browse change` needs a number: `rit browse change <number>`", { code: "invalid_argument" });
    url = `${base}/pulls/${options.number}`;
  }
  if (!options.printUrl) io.openUrl?.(url);
  return { url };
}
