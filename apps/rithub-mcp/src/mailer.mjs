// Sends the `rit signup --email` one-time code. Reuses the box's existing
// SMTP mailbox (RAGO_SMTP_HOST/PORT/USERNAME/PASSWORD in
// /etc/products/rago.env) rather than standing up a new mail path --
// that's the exact same mailbox + the same STARTTLS/AUTH LOGIN shape
// apps/rithub-lifecycle/rithub-lifecycle.py's own `send_mail()` already
// uses from this same box, see that file's header comment. No new
// dependency (this repo's CLI package already keeps "zero deps" as a
// stated goal, and the server side had none either) -- a minimal
// SMTP/STARTTLS client in ~90 lines instead of pulling in nodemailer.
import { readFileSync, existsSync } from "node:fs";
import { connect as tlsConnect } from "node:tls";
import { Socket } from "node:net";

const RAGO_ENV_FILE = process.env.RAGO_ENV_FILE || "/etc/products/rago.env";

function parseEnvFile(text) {
  const out = {};
  for (const line of text.split("\n")) {
    const trimmed = line.trim();
    if (!trimmed || trimmed.startsWith("#")) continue;
    const eq = trimmed.indexOf("=");
    if (eq === -1) continue;
    const key = trimmed.slice(0, eq).trim();
    let value = trimmed.slice(eq + 1).trim();
    if ((value.startsWith('"') && value.endsWith('"')) || (value.startsWith("'") && value.endsWith("'"))) value = value.slice(1, -1);
    out[key] = value;
  }
  return out;
}

/** Reads the RAGO SMTP mailbox's creds, env-first (so a test or a differently-deployed box can override), then the shared env file every other RAGO-mail script on this box already reads. */
export function smtpConfigFromEnv(env = process.env) {
  let fileVars = {};
  if (existsSync(RAGO_ENV_FILE)) {
    try {
      fileVars = parseEnvFile(readFileSync(RAGO_ENV_FILE, "utf8"));
    } catch {
      fileVars = {};
    }
  }
  const get = (key) => env[key] ?? fileVars[key];
  const host = get("RAGO_SMTP_HOST");
  const port = Number(get("RAGO_SMTP_PORT") || 587);
  const user = get("RAGO_SMTP_USERNAME");
  const pass = get("RAGO_SMTP_PASSWORD");
  if (!host || !user || !pass) return null;
  return { host, port, user, pass };
}

function readLine(socket) {
  return new Promise((resolve, reject) => {
    const onData = (chunk) => {
      cleanup();
      resolve(chunk.toString("utf8"));
    };
    const onError = (err) => {
      cleanup();
      reject(err);
    };
    function cleanup() {
      socket.off("data", onData);
      socket.off("error", onError);
    }
    socket.on("data", onData);
    socket.on("error", onError);
  });
}

function writeAndRead(socket, line) {
  socket.write(`${line}\r\n`);
  return readLine(socket);
}

function expectCode(response, ...codes) {
  const code = Number(String(response).slice(0, 3));
  if (!codes.includes(code)) throw new Error(`unexpected SMTP response: ${response.trim()}`);
}

/** A deliberately small SMTP/STARTTLS client -- just enough for one plain-text send through one authenticated mailbox. Not a general mail library. */
export async function sendMail({ smtp, from, fromName, to, subject, text, connectFn }) {
  if (!smtp) throw new Error("SMTP is not configured (RAGO_SMTP_* missing)");
  const plainSocket = (connectFn ?? ((host, port) => new Socket().connect(port, host)))(smtp.host, smtp.port);
  await new Promise((resolve, reject) => {
    plainSocket.once("connect", resolve);
    plainSocket.once("error", reject);
  });
  expectCode(await readLine(plainSocket), 220);
  expectCode(await writeAndRead(plainSocket, `EHLO rithub.dev`), 250);
  expectCode(await writeAndRead(plainSocket, "STARTTLS"), 220);

  const socket = await new Promise((resolve, reject) => {
    const secure = tlsConnect({ socket: plainSocket, servername: smtp.host }, () => resolve(secure));
    secure.once("error", reject);
  });

  expectCode(await writeAndRead(socket, `EHLO rithub.dev`), 250);
  // OCI Email Delivery's relay only advertises PLAIN (confirmed live,
  // 2026-12-03: AUTH LOGIN got back "504 The requested authentication
  // mechanism is not supported") -- one line, no multi-step prompt, per
  // RFC 4616: base64("\0<user>\0<pass>").
  const plainAuth = Buffer.from(`\u0000${smtp.user}\u0000${smtp.pass}`, "utf8").toString("base64");
  expectCode(await writeAndRead(socket, `AUTH PLAIN ${plainAuth}`), 235);
  expectCode(await writeAndRead(socket, `MAIL FROM:<${from}>`), 250);
  expectCode(await writeAndRead(socket, `RCPT TO:<${to}>`), 250);
  expectCode(await writeAndRead(socket, "DATA"), 354);

  const headers = [`From: ${fromName} <${from}>`, `To: <${to}>`, `Subject: ${subject}`, "MIME-Version: 1.0", "Content-Type: text/plain; charset=utf-8"].join("\r\n");
  const body = text.replace(/\n/g, "\r\n").replace(/^\./gm, "..");
  expectCode(await writeAndRead(socket, `${headers}\r\n\r\n${body}\r\n.`), 250);
  await writeAndRead(socket, "QUIT").catch(() => {});
  socket.end();
  return true;
}

/** `rit signup --email`'s one-time-code mail -- the only message this module sends. Default From matches the exact already-approved OCI Email Delivery sender `apps/rithub-lifecycle/rithub-lifecycle.py`'s own `MAIL_FROM` uses (`team@go.rithub.dev`) -- an unapproved From on OCI's relay bounces/rejects, so this must not invent a new address. */
export async function sendSignupCode({ to, code, env, connectFn }) {
  const smtp = smtpConfigFromEnv(env);
  const from = (env ?? process.env).AGENT_SIGNUP_MAIL_FROM || "team@go.rithub.dev";
  return sendMail({
    smtp,
    from,
    fromName: "Rithub",
    to,
    subject: `${code} is your Rithub signup code`,
    text: `Your one-time Rithub signup code: ${code}\n\nIt expires in 10 minutes. Run:\n\n  rit signup --verify ${code}\n\nDidn't request this? Ignore this email -- no account was created.\n`,
    connectFn,
  });
}
