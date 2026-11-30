// Best-effort "open this URL in the default browser" for `rit login`
// (interactive sign-in) and `rit browse`. Never throws and never blocks:
// a headless box or a sandboxed agent with no display simply won't have
// anything happen, which is fine -- the URL is always printed too.
import { spawn } from "node:child_process";

export function openUrl(url) {
  try {
    const [cmd, args] =
      process.platform === "darwin" ? ["open", [url]] : process.platform === "win32" ? ["cmd", ["/c", "start", "", url]] : ["xdg-open", [url]];
    const child = spawn(cmd, args, { stdio: "ignore", detached: true });
    child.on("error", () => {}); // no browser/display available -- caller already printed the URL
    child.unref();
    return true;
  } catch {
    return false;
  }
}
