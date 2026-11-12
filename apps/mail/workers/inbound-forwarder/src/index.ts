// Cloudflare Email Worker: receives mail from Email Routing and hands the raw
// RFC 5322 message to mail-inbound's HTTPS ingest with an HMAC. Scribase Mail
// never listens on port 25; Cloudflare's MX does, this worker is the bridge.
//
// Responses from the ingest and what the sender's MTA sees:
//   202  accepted                     -> 250 (Cloudflare accepts)
//   404  unknown_recipient            -> permanent reject 550 5.1.1
//   403  relay_denied                 -> permanent reject 550 5.7.1
//   413  too_large                    -> permanent reject 552 5.3.4
//   401/5xx/network error             -> throw => Cloudflare answers 4xx, sender retries

// Explicit extension so Node (type-stripping) and wrangler/esbuild both resolve it.
import { signRequest, signedHeaders } from "./sign.ts";

export interface Env {
  INGEST_URL: string;
  INGEST_SECRET: string;
  ALLOWED_RCPT_DOMAINS?: string;
}

// Minimal structural type for ForwardableEmailMessage so the worker builds
// without @cloudflare/workers-types installed.
export interface EmailMessageLike {
  readonly from: string;
  readonly to: string;
  readonly headers: Headers;
  readonly raw: ReadableStream<Uint8Array>;
  readonly rawSize: number;
  setReject(reason: string): void;
}

const MAX_RAW_BYTES = 25 * 1024 * 1024;

function domainOf(address: string): string {
  const at = address.lastIndexOf("@");
  return at < 0 ? "" : address.slice(at + 1).toLowerCase().replace(/\.$/, "");
}

export function recipientAllowed(to: string, allowed: string | undefined): boolean {
  if (!allowed) return true;
  const list = allowed.split(",").map((d) => d.trim().toLowerCase()).filter(Boolean);
  return list.includes(domainOf(to));
}

export async function forwardToIngest(message: EmailMessageLike, env: Env, fetchImpl: typeof fetch = fetch): Promise<Response> {
  if (!env.INGEST_SECRET) throw new Error("INGEST_SECRET is not configured");
  if (message.rawSize > MAX_RAW_BYTES) {
    message.setReject("552 5.3.4 Message too large");
    return new Response(null, { status: 413 });
  }
  if (!recipientAllowed(message.to, env.ALLOWED_RCPT_DOMAINS)) {
    message.setReject("550 5.7.1 Relaying denied");
    return new Response(null, { status: 403 });
  }
  // message.raw is single-use: buffer it once.
  const body = await new Response(message.raw).arrayBuffer();
  const timestamp = Math.floor(Date.now() / 1000).toString();
  const signature = await signRequest(env.INGEST_SECRET, timestamp, message.from, message.to, body);
  const url = env.INGEST_URL.replace(/\/$/, "") + "/inbound/raw";
  const res = await fetchImpl(url, { method: "POST", headers: signedHeaders(timestamp, message.from, message.to, signature), body });

  if (res.status === 202) return res;
  const text = await res.text().catch(() => "");
  if (res.status === 404) {
    message.setReject("550 5.1.1 The email account that you tried to reach does not exist");
    return res;
  }
  if (res.status === 403) {
    message.setReject("550 5.7.1 Relaying denied");
    return res;
  }
  if (res.status === 413 || res.status === 422) {
    message.setReject(res.status === 413 ? "552 5.3.4 Message too large" : "501 5.1.3 Bad recipient address syntax");
    return res;
  }
  // 401 (clock/secret problem on our side), 5xx, anything else: make the
  // sending MTA retry rather than losing or bouncing the message.
  throw new Error(`ingest answered ${res.status}: ${text.slice(0, 200)}`);
}

export default {
  async email(message: EmailMessageLike, env: Env): Promise<void> {
    const res = await forwardToIngest(message, env);
    console.log(JSON.stringify({ from: message.from, to: message.to, size: message.rawSize, status: res.status }));
  },

  // Not an HTTP service; keep the public hostname quiet.
  async fetch(): Promise<Response> {
    return new Response("scribase-mail-inbound-forwarder: email only", { status: 404 });
  },
};
