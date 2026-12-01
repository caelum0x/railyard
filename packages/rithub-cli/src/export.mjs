// `rit export` -- RIT-RET (2026-12-01): the CLI half of the full account
// export (the other half is the one-click "Export your account" page at
// https://rithub.dev/export). Same job, same server
// (apps/rithub-export): this just saves a browser round trip for a
// caller that already has its own token. Polls until the archive is
// ready, then downloads it straight to disk.
import { writeFileSync } from "node:fs";
import { CliError, DEFAULT_API_URL } from "./init.mjs";
import { resolveSession } from "./config.mjs";

const POLL_INTERVAL_MS = 2000;
const MAX_WAIT_MS = 20 * 60_000; // a real multi-repo export can take a while; this is a ceiling, not a target

async function jsonCall(io, apiUrl, path, init, token) {
  const res = await io.fetchImpl(`${apiUrl}${path}`, {
    ...init,
    headers: { accept: "application/json", "user-agent": "rithub-cli", "content-type": "application/json", authorization: `token ${token}`, ...(init?.headers ?? {}) },
  });
  const text = await res.text();
  let body = null;
  try {
    body = text ? JSON.parse(text) : null;
  } catch {
    body = { message: text.slice(0, 300) };
  }
  return { status: res.status, body };
}

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

/** `rit export [--output <path>] [--nightly on|off]`. With `--nightly`,
 * just toggles the opt-in server-side nightly copy and returns -- no
 * export runs. Otherwise starts one, polls `GET /export/api/jobs/:id`
 * until `done`/`failed`, then downloads the finished archive. */
export async function runExport(options, io) {
  const apiUrl = (options.apiUrl ?? io.env.RITHUB_API_URL ?? DEFAULT_API_URL).replace(/\/+$/, "");
  const session = resolveSession(io, { apiUrl });
  if (!session) throw new CliError("not logged in -- run `rit login`", { code: "not_logged_in" });

  if (options.nightly) {
    const enabled = options.nightly === "on";
    const { status, body } = await jsonCall(io, apiUrl, "/export/api/nightly", { method: "POST", body: JSON.stringify({ enabled }) }, session.token);
    if (status !== 200) throw new CliError(`could not set the nightly export preference (HTTP ${status}): ${body?.error ?? "unknown error"}`, { code: "export_failed" });
    return { nightly: body.enabled };
  }

  const started = await jsonCall(io, apiUrl, "/export/api/start", { method: "POST" }, session.token);
  if (started.status !== 202) {
    throw new CliError(`could not start the export (HTTP ${started.status}): ${started.body?.error ?? "unknown error"}`, { code: "export_failed" });
  }
  const jobId = started.body.id;
  io.out(`Export started (${jobId}), waiting...`);

  const deadline = (io.now?.() ?? Date.now()) + MAX_WAIT_MS;
  let job = null;
  while ((io.now?.() ?? Date.now()) < deadline) {
    await (io.sleep ?? sleep)(POLL_INTERVAL_MS);
    const polled = await jsonCall(io, apiUrl, `/export/api/jobs/${jobId}`, { method: "GET" }, session.token);
    if (polled.status !== 200) throw new CliError(`lost track of the export job (HTTP ${polled.status})`, { code: "export_failed" });
    job = polled.body;
    if (job.status === "done" || job.status === "failed") break;
  }
  if (!job || (job.status !== "done" && job.status !== "failed")) {
    throw new CliError(`the export is still running after ${Math.round(MAX_WAIT_MS / 60000)} minutes -- check https://rithub.dev/export for status`, { code: "export_timeout" });
  }
  if (job.status === "failed") {
    throw new CliError(`the export failed: ${job.error ?? "unknown error"}`, { code: "export_failed" });
  }

  const outputPath = options.output ?? `rithub-export-${session.username ?? "account"}-${jobId}.tar.gz`;
  const res = await io.fetchImpl(`${apiUrl}/export/download/${jobId}`, { headers: { authorization: `token ${session.token}`, "user-agent": "rithub-cli" } });
  if (res.status !== 200) throw new CliError(`could not download the finished archive (HTTP ${res.status})`, { code: "export_failed" });
  const buf = Buffer.from(await res.arrayBuffer());
  writeFileSync(outputPath, buf);
  return { id: jobId, output: outputPath, size_bytes: buf.length, totals: job.totals };
}
