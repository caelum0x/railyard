import { ApiKeys } from "./api-keys";
import { Auth } from "./auth";
import { Domains } from "./domains";
import { Batch, Emails } from "./emails";
import { DEFAULT_BASE_URL, Http } from "./http";
import { Webhooks } from "./webhooks";

export interface ScribaseMailOptions {
  /** API origin, no trailing slash. Default `SCRIBASE_MAIL_BASE_URL` or `https://mail-api.scribase.com`. */
  baseUrl?: string;
  /** Bearer token for `auth.admin.*` (the server's `AUTH_ADMIN_TOKEN`). */
  adminToken?: string;
  /** Custom fetch (tests, or runtimes that hand you a bound fetch). */
  fetch?: typeof fetch;
  userAgent?: string;
}

function envVar(name: string): string | undefined {
  const env = (globalThis as { process?: { env?: Record<string, string | undefined> } }).process?.env;
  return env?.[name];
}

/**
 * Scribase Mail client.
 *
 * ```ts
 * const mail = new ScribaseMail(process.env.SCRIBASE_MAIL_API_KEY);
 * const { data, error } = await mail.emails.send({ from, to, subject, html });
 * ```
 */
export class ScribaseMail {
  readonly emails: Emails;
  /** Resend parity: `mail.batch.send([...])` is the same as `mail.emails.batch([...])`. */
  readonly batch: Batch;
  readonly domains: Domains;
  readonly apiKeys: ApiKeys;
  readonly webhooks: Webhooks;
  readonly auth: Auth;
  readonly baseUrl: string;

  constructor(apiKey?: string, options: ScribaseMailOptions = {}) {
    const http = new Http({
      baseUrl: options.baseUrl ?? envVar("SCRIBASE_MAIL_BASE_URL") ?? DEFAULT_BASE_URL,
      apiKey: apiKey ?? envVar("SCRIBASE_MAIL_API_KEY"),
      adminToken: options.adminToken ?? envVar("SCRIBASE_MAIL_ADMIN_TOKEN"),
      fetch: options.fetch,
      userAgent: options.userAgent,
    });
    this.baseUrl = http.baseUrl;
    this.emails = new Emails(http);
    this.batch = new Batch(this.emails);
    this.domains = new Domains(http);
    this.apiKeys = new ApiKeys(http);
    this.webhooks = new Webhooks(http);
    this.auth = new Auth(http);
  }
}

export { verifyWebhookSignature, WebhookVerificationError } from "./webhooks";
export { verifyJwt, decodeJwt, JwtVerificationError } from "./jwt";
export { DEFAULT_BASE_URL, SDK_VERSION } from "./http";
export type * from "./types";
