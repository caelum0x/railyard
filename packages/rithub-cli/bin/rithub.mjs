#!/usr/bin/env node
import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync, existsSync, mkdirSync, chmodSync, rmSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { createRequire } from "node:module";
import { homedir } from "node:os";

const loadNative = createRequire(import.meta.url);

import { main } from "../src/cli.mjs";
import { openUrl } from "../src/open-browser.mjs";

const pkg = JSON.parse(readFileSync(join(dirname(fileURLToPath(import.meta.url)), "..", "package.json"), "utf8"));

/** Reads a token from the terminal with the input hidden -- used by `rit
 * login` when no `--token`/`RITHUB_TOKEN` was given. Piped/non-interactive
 * stdin (CI, another process) is read whole instead of char-by-char, so
 * `echo $TOKEN | rit login` works without a TTY. Never echoes what was
 * typed, not even as `*` (simplest correct thing; avoids cursor-position
 * bugs entirely). */
function promptHidden(message) {
  return new Promise((resolve) => {
    if (!process.stdin.isTTY) {
      let data = "";
      process.stdin.setEncoding("utf8");
      process.stdin.on("data", (chunk) => (data += chunk));
      process.stdin.on("end", () => resolve(data));
      process.stdin.on("error", () => resolve(data));
      return;
    }
    process.stdout.write(message);
    const { stdin } = process;
    stdin.resume();
    stdin.setRawMode(true);
    stdin.setEncoding("utf8");
    let value = "";
    const finish = (result) => {
      stdin.setRawMode(false);
      stdin.pause();
      stdin.removeListener("data", onData);
      process.stdout.write("\n");
      resolve(result);
    };
    function onData(char) {
      if (char === "\n" || char === "\r" || char === "\u0004") {
        finish(value);
      } else if (char === "\u0003") {
        finish(value); // Ctrl+C: stop reading, let the caller fail on an empty token
      } else if (char === "\u007f" || char === "\b") {
        value = value.slice(0, -1);
      } else {
        value += char;
      }
    }
    stdin.on("data", onData);
  });
}

const code = await main(process.argv.slice(2), {
  env: process.env,
  cwd: process.cwd(),
  homeDir: homedir(),
  version: pkg.version,
  out: (s) => process.stdout.write(`${s}\n`),
  err: (s) => process.stderr.write(`${s}\n`),
  now: () => Date.now(),
  fetchImpl: fetch,
  promptHidden,
  // Reads all of stdin to completion -- used only by `rit evidence
  // hook run`, which git's pre-push hook always invokes with a real piped
  // redirect (never an interactive TTY), so this never blocks waiting for
  // a human to type something. Resolves "" immediately for an actual TTY
  // rather than hanging, as a defensive fallback.
  readStdin: () =>
    new Promise((resolve) => {
      if (process.stdin.isTTY) {
        resolve("");
        return;
      }
      let data = "";
      process.stdin.setEncoding("utf8");
      process.stdin.on("data", (chunk) => (data += chunk));
      process.stdin.on("end", () => resolve(data));
      process.stdin.on("error", () => resolve(data));
    }),
  isTTY: process.stdin.isTTY === true,
  openUrl,
  exists: (path) => existsSync(path),
  readFile: (path) => (existsSync(path) ? readFileSync(path, "utf8") : null),
  writeFile: (path, contents, opts) => {
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, contents);
    if (opts?.mode !== undefined) chmodSync(path, opts.mode);
  },
  unlink: (path) => {
    try {
      rmSync(path, { force: true });
    } catch {
      // best-effort: logout must not crash if the file is already gone or unreadable
    }
  },
  run: (command, args, cwd) => {
    try {
      // GIT_TERMINAL_PROMPT=0: a credential prompt in a non-interactive CLI
      // (an agent, CI) would otherwise hang forever instead of failing with
      // a message we can print. Interactive logins go through `rit login`,
      // not a git credential prompt.
      const output = execFileSync(command, args, { cwd, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"], env: { ...process.env, GIT_TERMINAL_PROMPT: "0" } });
      return { ok: true, output };
    } catch (err) {
      return { ok: false, output: `${err.stdout ?? ""}${err.stderr ?? err.message ?? ""}` };
    }
  },
  // `workspace.mjs`'s only way to reach the `rit-workspaces-node` addon:
  // a real in-process `require()` on its compiled `.node` file (RIT,
  // 2026-12-08) -- never a subprocess. `createRequire` is Node's own
  // built-in module loader, so this adds no npm dependency to a package
  // whose own description says "zero deps".
  loadNative,
});
process.exit(code);
