// Glues jobStore (bookkeeping) + exportJob (the actual work) + `tar`
// (one archive file) together, used by both a manual (web/`rit export`)
// request and the opt-in nightly sweep (nightly.mjs). One job at a time
// for the whole box -- see jobStore.mjs's header comment.
import { mkdtempSync, rmSync, existsSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { execFile } from "node:child_process";
import { promisify } from "node:util";
import { runAccountExport, archiveSizeBytes } from "./exportJob.mjs";
import * as jobStore from "./jobStore.mjs";

const execFileP = promisify(execFile);

async function tarWorkDir(workDir, destFile) {
  await execFileP("tar", ["-czf", destFile, "-C", workDir, "."], { maxBuffer: 16 * 1024 * 1024 });
}

/** Runs one export job to completion (or failure), updating `jobStore` as
 * it goes. Never throws -- a failure is recorded on the job, not
 * propagated, so a background/nightly caller doesn't need its own
 * try/catch at every call site. */
export async function executeJob(job, { token }) {
  jobStore.markRunning(job.id);
  const workDir = mkdtempSync(join(tmpdir(), `rithub-export-${job.login}-`));
  try {
    const manifest = await runAccountExport({
      login: job.login,
      token,
      workDir,
      log: (line) => jobStore.appendLog(job.id, line),
    });
    const archiveName = `${job.login}-${job.id}.tar.gz`;
    const destFile = jobStore.archiveFullPath(archiveName);
    jobStore.appendLog(job.id, "creating archive...");
    await tarWorkDir(workDir, destFile);
    const sizeBytes = archiveSizeBytes(destFile);
    jobStore.appendLog(job.id, `archive ready: ${archiveName} (${sizeBytes} bytes)`);
    jobStore.markDone(job.id, { archiveFile: archiveName, sizeBytes, totals: manifest.totals });
  } catch (err) {
    jobStore.appendLog(job.id, `failed: ${err?.message || err}`);
    jobStore.markFailed(job.id, err);
  } finally {
    try {
      rmSync(workDir, { recursive: true, force: true });
    } catch {
      /* best effort */
    }
  }
}
