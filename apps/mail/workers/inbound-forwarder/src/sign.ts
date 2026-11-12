// HMAC request signing shared with crates/mail-inbound/src/ingest/auth.rs.
//
//   signing string = "v1\n<unix seconds>\n<envelope from>\n<envelope to>\n<sha256 hex of body>"
//   X-Scribase-Signature: v1=<hex HMAC-SHA256(secret, signing string)>

const enc = new TextEncoder();

function hex(buf: ArrayBuffer): string {
  return Array.from(new Uint8Array(buf), (b) => b.toString(16).padStart(2, "0")).join("");
}

export async function sha256Hex(body: ArrayBuffer): Promise<string> {
  return hex(await crypto.subtle.digest("SHA-256", body));
}

export function signingString(timestamp: string, from: string, to: string, bodySha256Hex: string): string {
  return `v1\n${timestamp}\n${from}\n${to}\n${bodySha256Hex}`;
}

export async function signRequest(
  secret: string,
  timestamp: string,
  from: string,
  to: string,
  body: ArrayBuffer,
): Promise<string> {
  const key = await crypto.subtle.importKey("raw", enc.encode(secret), { name: "HMAC", hash: "SHA-256" }, false, ["sign"]);
  const payload = signingString(timestamp, from, to, await sha256Hex(body));
  const mac = await crypto.subtle.sign("HMAC", key, enc.encode(payload));
  return `v1=${hex(mac)}`;
}

export function signedHeaders(timestamp: string, from: string, to: string, signature: string): Record<string, string> {
  return {
    "content-type": "message/rfc822",
    "x-scribase-timestamp": timestamp,
    "x-scribase-envelope-from": from,
    "x-scribase-envelope-to": to,
    "x-scribase-signature": signature,
    "x-scribase-via": "cloudflare-email-routing",
  };
}
