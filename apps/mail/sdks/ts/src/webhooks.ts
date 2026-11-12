import { base64ToBytes, subtle, utf8 } from "./base64";
import { Http } from "./http";
import type {
  CreateWebhookRequest,
  CreateWebhookResponse,
  DeletedRef,
  ListResponse,
  ObjectRef,
  RequestOptions,
  Result,
  UpdateWebhookRequest,
  VerifyWebhookOptions,
  Webhook,
  WebhookEvent,
} from "./types";

const DEFAULT_TOLERANCE_SECONDS = 300;

export class WebhookVerificationError extends Error {
  override readonly name = "WebhookVerificationError";
}

type HeaderSource = Headers | Record<string, string | string[] | undefined> | { get(name: string): string | null };

function header(headers: HeaderSource, ...names: string[]): string | undefined {
  for (const name of names) {
    if (typeof (headers as { get?: unknown }).get === "function") {
      const v = (headers as { get(n: string): string | null }).get(name);
      if (v) return v;
      continue;
    }
    const record = headers as Record<string, string | string[] | undefined>;
    const direct = record[name] ?? record[name.toLowerCase()];
    const found = direct ?? Object.entries(record).find(([k]) => k.toLowerCase() === name.toLowerCase())?.[1];
    if (Array.isArray(found)) return found[0];
    if (found) return found;
  }
  return undefined;
}

/**
 * Verify a webhook delivery. The server signs `"{id}.{timestamp}.{body}"`
 * with HMAC-SHA256 keyed by the base64-decoded part of the `whsec_` secret
 * and sends it as `webhook-signature: v1,<base64>` (and the same values under
 * `svix-*`). Verification is constant-time via `crypto.subtle.verify`.
 */
export async function verifyWebhookSignature<T = WebhookEvent>(
  payload: string | Uint8Array,
  headers: HeaderSource,
  secret: string,
  options: VerifyWebhookOptions = {},
): Promise<T> {
  const id = header(headers, "webhook-id", "svix-id");
  const timestamp = header(headers, "webhook-timestamp", "svix-timestamp");
  const signatures = header(headers, "webhook-signature", "svix-signature");
  if (!id || !timestamp || !signatures) {
    throw new WebhookVerificationError("Missing webhook-id, webhook-timestamp or webhook-signature header.");
  }
  const ts = Number(timestamp);
  if (!Number.isInteger(ts)) throw new WebhookVerificationError("webhook-timestamp is not an integer.");
  const now = options.now ?? Math.floor(Date.now() / 1000);
  const tolerance = options.toleranceSeconds ?? DEFAULT_TOLERANCE_SECONDS;
  if (Math.abs(now - ts) > tolerance) throw new WebhookVerificationError("webhook-timestamp is outside the tolerance window.");

  const body = typeof payload === "string" ? payload : new TextDecoder().decode(payload);
  const key = await importSecret(secret);
  const message = utf8.encode(`${id}.${ts}.${body}`);
  const crypto = await subtle();

  for (const candidate of signatures.split(/\s+/)) {
    const [version, value] = candidate.split(",", 2);
    if (version !== "v1" || !value) continue;
    let bytes: Uint8Array<ArrayBuffer>;
    try {
      bytes = base64ToBytes(value);
    } catch {
      continue;
    }
    if (await crypto.verify("HMAC", key, bytes, message)) {
      return JSON.parse(body) as T;
    }
  }
  throw new WebhookVerificationError("No signature matched.");
}

async function importSecret(secret: string): Promise<CryptoKey> {
  const raw = secret.startsWith("whsec_") ? secret.slice("whsec_".length) : secret;
  let keyBytes: Uint8Array<ArrayBuffer>;
  try {
    keyBytes = base64ToBytes(raw);
  } catch {
    throw new WebhookVerificationError("Webhook secret is not base64.");
  }
  const crypto = await subtle();
  return crypto.importKey("raw", keyBytes, { name: "HMAC", hash: "SHA-256" }, false, ["verify"]);
}

/** `/webhooks` (full-access keys only) plus signature verification. */
export class Webhooks {
  constructor(private readonly http: Http) {}

  /** `POST /webhooks`: returns the `signing_secret` once (also readable with `get`). */
  create(payload: CreateWebhookRequest, options?: RequestOptions): Promise<Result<CreateWebhookResponse>> {
    return this.http.post<CreateWebhookResponse>("/webhooks", payload, options);
  }

  /** `GET /webhooks` */
  list(options?: RequestOptions): Promise<Result<ListResponse<Webhook>>> {
    return this.http.get<ListResponse<Webhook>>("/webhooks", options);
  }

  /** `GET /webhooks/{id}`: includes `signing_secret`. */
  get(id: string, options?: RequestOptions): Promise<Result<Webhook>> {
    return this.http.get<Webhook>(`/webhooks/${encodeURIComponent(id)}`, options);
  }

  /** `PATCH /webhooks/{id}` */
  update(id: string, payload: UpdateWebhookRequest, options?: RequestOptions): Promise<Result<ObjectRef>> {
    return this.http.patch<ObjectRef>(`/webhooks/${encodeURIComponent(id)}`, payload, options);
  }

  /** `DELETE /webhooks/{id}` */
  remove(id: string, options?: RequestOptions): Promise<Result<DeletedRef>> {
    return this.http.delete<DeletedRef>(`/webhooks/${encodeURIComponent(id)}`, options);
  }

  /**
   * Verify an incoming delivery and return the parsed event. Throws
   * `WebhookVerificationError` on any mismatch. Pass the raw request body,
   * not a re-serialized object.
   */
  verify<T = WebhookEvent>(payload: string | Uint8Array, headers: HeaderSource, secret: string, options?: VerifyWebhookOptions): Promise<T> {
    return verifyWebhookSignature<T>(payload, headers, secret, options);
  }
}
