// Minimal Dodo Payments client: just the two calls this service needs
// (create a checkout session, verify an incoming webhook signature).
// No SDK dependency -- plain https + crypto, same pattern as rithub-mcp's
// zero-dep style. Live mode only (RIT-MON ships a real paid plan).

import https from "node:https";
import crypto from "node:crypto";

const DODO_LIVE_BASE = "https://live.dodopayments.com";

function postJson(path, apiKey, body) {
  const payload = JSON.stringify(body);
  return new Promise((resolve, reject) => {
    const req = https.request(
      `${DODO_LIVE_BASE}${path}`,
      {
        method: "POST",
        headers: {
          Authorization: `Bearer ${apiKey}`,
          "Content-Type": "application/json",
          "Content-Length": Buffer.byteLength(payload),
        },
      },
      (res) => {
        let data = "";
        res.on("data", (chunk) => (data += chunk));
        res.on("end", () => {
          if (res.statusCode && res.statusCode >= 200 && res.statusCode < 300) {
            try {
              resolve(data ? JSON.parse(data) : {});
            } catch (err) {
              reject(new Error(`dodo: bad JSON response (${err.message})`));
            }
          } else {
            reject(new Error(`dodo ${path} failed: ${res.statusCode} ${data.slice(0, 300)}`));
          }
        });
      },
    );
    req.on("error", reject);
    req.write(payload);
    req.end();
  });
}

/**
 * Create a checkout session for one product. Returns the hosted checkout
 * URL to redirect the browser to. Customer email is intentionally omitted
 * when unknown -- Dodo's hosted checkout page collects it itself; we never
 * grant access from this call, only from a verified webhook later.
 */
export async function createCheckoutSession({ apiKey, productId, email, name, returnUrl, cancelUrl, metadata }) {
  const body = {
    product_cart: [{ product_id: productId, quantity: 1 }],
    return_url: returnUrl,
  };
  if (cancelUrl) {
    body.cancel_url = cancelUrl;
  }
  if (email) {
    body.customer = name ? { email, name } : { email };
  }
  if (metadata && Object.keys(metadata).length > 0) {
    body.metadata = metadata;
  }
  const out = await postJson("/checkouts", apiKey, body);
  if (!out.checkout_url || !/^https:\/\//.test(out.checkout_url)) {
    throw new Error("dodo: checkout session did not return a checkout_url");
  }
  return { checkoutUrl: out.checkout_url, sessionId: out.session_id ?? null };
}

/**
 * Verify a Dodo (Standard Webhooks) signature and return the parsed event.
 * Throws on any missing header, expired timestamp, or signature mismatch.
 * Mirrors the standardwebhooks package's exact algorithm:
 *   key = base64_decode(secret without the "whsec_" prefix)
 *   signed message = `${webhookId}.${webhookTimestampSeconds}.${rawBody}`
 *   signature = base64( HMAC-SHA256(key, message) ), compared as "v1,<sig>"
 */
export function verifyWebhook({ secret, headers, rawBody, toleranceSeconds = 300 }) {
  const id = headers["webhook-id"];
  const timestamp = headers["webhook-timestamp"];
  const signatureHeader = headers["webhook-signature"];
  if (!id || !timestamp || !signatureHeader) {
    throw new Error("webhook: missing webhook-id/webhook-timestamp/webhook-signature header");
  }
  const ts = parseInt(timestamp, 10);
  if (!Number.isFinite(ts)) throw new Error("webhook: invalid webhook-timestamp");
  const now = Math.floor(Date.now() / 1000);
  if (Math.abs(now - ts) > toleranceSeconds) {
    throw new Error("webhook: timestamp outside tolerance window");
  }

  const rawSecret = secret.startsWith("whsec_") ? secret.slice("whsec_".length) : secret;
  const key = Buffer.from(rawSecret, "base64");
  const toSign = `${id}.${ts}.${rawBody}`;
  const expected = crypto.createHmac("sha256", key).update(toSign).digest("base64");

  const candidates = signatureHeader.split(" ");
  let matched = false;
  for (const candidate of candidates) {
    const [version, sig] = candidate.split(",");
    if (version !== "v1" || !sig) continue;
    const a = Buffer.from(sig);
    const b = Buffer.from(expected);
    if (a.length === b.length && crypto.timingSafeEqual(a, b)) {
      matched = true;
      break;
    }
  }
  if (!matched) throw new Error("webhook: signature mismatch");
  return JSON.parse(rawBody);
}
