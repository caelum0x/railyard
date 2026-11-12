/**
 * Wire types for the Scribase Mail API. Shapes follow the server's JSON
 * exactly (snake_case), so a response can be used without renaming fields.
 */

/** Error body returned by the API: `{ statusCode, name, message }`. */
export interface ErrorResponse {
  statusCode: number;
  /** Machine-readable error name, e.g. `validation_error`, `missing_api_key`. */
  name: string;
  message: string;
}

/** Every SDK call resolves to this; never throws on HTTP errors. */
export type Result<T> =
  | { data: T; error: null }
  | { data: null; error: ErrorResponse };

export interface ListResponse<T> {
  object: "list";
  has_more: boolean;
  data: T[];
}

export interface ObjectRef {
  object: string;
  id: string;
}

export interface DeletedRef extends ObjectRef {
  deleted: true;
}

export interface RequestOptions {
  /** Sent as `Idempotency-Key`; 1-256 characters, replayed for 24 hours. */
  idempotencyKey?: string;
  /** Abort signal for the underlying fetch. */
  signal?: AbortSignal;
}

// ---------------------------------------------------------------- emails

export interface Tag {
  name: string;
  value: string;
}

export interface Attachment {
  filename: string;
  /** Base64-encoded content. */
  content: string;
  /** Snake_case or camelCase; both are accepted. */
  content_type?: string;
  contentType?: string;
  /** Content-ID for inline images. */
  cid?: string;
}

export interface SendEmailRequest {
  from: string;
  to: string | string[];
  subject: string;
  html?: string;
  text?: string;
  cc?: string | string[];
  bcc?: string | string[];
  /** Snake_case or camelCase; both are accepted. */
  reply_to?: string | string[];
  replyTo?: string | string[];
  /** ISO 8601 / RFC 3339 timestamp, e.g. `2026-11-13T10:00:00Z`. Max 30 days ahead. */
  scheduled_at?: string;
  scheduledAt?: string;
  headers?: Record<string, string>;
  attachments?: Attachment[];
  tags?: Tag[];
}

export interface SendEmailResponse {
  id: string;
}

export interface BatchSendResponse {
  data: SendEmailResponse[];
}

export type EmailStatus =
  | "queued"
  | "scheduled"
  | "sent"
  | "delivered"
  | "delivery_delayed"
  | "bounced"
  | "complained"
  | "failed"
  | "canceled"
  | "opened"
  | "clicked";

export interface Email {
  object: "email";
  id: string;
  message_id: string;
  to: string[];
  from: string;
  created_at: string;
  subject: string;
  html: string | null;
  text: string | null;
  bcc: string[];
  cc: string[];
  reply_to: string[];
  last_event: EmailStatus;
  scheduled_at: string | null;
  tags: Tag[];
}

export type EmailSummary = Omit<Email, "object" | "html" | "text" | "tags">;

export interface ListEmailsOptions {
  /** 1-100, default 20. */
  limit?: number;
  /** Cursor: id of the last item on the previous page. */
  after?: string;
  before?: string;
}

export interface UpdateEmailRequest {
  scheduled_at?: string;
  scheduledAt?: string;
}

export interface ReportEmailEventRequest {
  type: "bounced" | "complained" | "delivered";
  recipient?: string;
  code?: number;
  message?: string;
}

// --------------------------------------------------------------- domains

export interface DnsRecord {
  record: "DKIM" | "SPF" | "DMARC" | string;
  name: string;
  type: "TXT" | "MX" | string;
  ttl: string;
  status: "not_started" | "pending" | "verified" | "failed" | string;
  value: string;
  priority?: number;
}

export type DomainStatus = "not_started" | "pending" | "verified" | "failed";

export interface Domain {
  object: "domain";
  id: string;
  name: string;
  status: DomainStatus;
  created_at: string;
  region: string;
  return_path: string;
  open_tracking: boolean;
  click_tracking: boolean;
  dkim_selector: string;
  capabilities: { sending: string; receiving: string };
  records: DnsRecord[];
}

export type DomainSummary = Pick<
  Domain,
  "id" | "name" | "status" | "created_at" | "region" | "open_tracking" | "click_tracking" | "capabilities"
>;

export interface CreateDomainRequest {
  name: string;
  region?: string;
  /** Sub-domain label for the return path, default `send`. */
  return_path?: string;
  returnPath?: string;
  open_tracking?: boolean;
  openTracking?: boolean;
  click_tracking?: boolean;
  clickTracking?: boolean;
}

export interface UpdateDomainRequest {
  open_tracking?: boolean;
  openTracking?: boolean;
  click_tracking?: boolean;
  clickTracking?: boolean;
}

// -------------------------------------------------------------- api keys

export type ApiKeyPermission = "full_access" | "sending_access";

export interface CreateApiKeyRequest {
  name: string;
  permission?: ApiKeyPermission;
  /** Only with `sending_access`: restrict the key to one domain. */
  domain_id?: string;
  domainId?: string;
}

export interface CreateApiKeyResponse {
  object: "api_key";
  id: string;
  /** Shown once. Store it; it cannot be retrieved later. */
  token: string;
}

export interface ApiKey {
  id: string;
  name: string;
  permission: ApiKeyPermission;
  domain_id: string | null;
  key_prefix: string;
  created_at: string;
  last_used_at: string | null;
}

// -------------------------------------------------------------- webhooks

export type WebhookEventType =
  | "email.sent"
  | "email.delivered"
  | "email.delivery_delayed"
  | "email.bounced"
  | "email.complained"
  | "email.failed"
  | "email.opened"
  | "email.clicked";

export interface CreateWebhookRequest {
  endpoint: string;
  events: WebhookEventType[];
}

export interface CreateWebhookResponse {
  object: "webhook";
  id: string;
  /** `whsec_...`; pass it to `webhooks.verify`. */
  signing_secret: string;
}

export interface Webhook {
  object: "webhook";
  id: string;
  created_at: string;
  status: "enabled" | "disabled";
  endpoint: string;
  events: WebhookEventType[];
  /** Present on `get` only. */
  signing_secret?: string;
}

export interface UpdateWebhookRequest {
  endpoint?: string;
  events?: WebhookEventType[];
  status?: "enabled" | "disabled";
}

/** Payload delivered to your endpoint. */
export interface WebhookEvent<T = WebhookEventData> {
  type: WebhookEventType;
  created_at: string;
  data: T;
}

export interface WebhookEventData {
  created_at: string;
  email_id: string;
  message_id: string;
  from: string;
  to: string[];
  cc: string[];
  bcc: string[];
  subject: string;
  tags: Record<string, string>;
  bounce?: { type: string; subType: string; message: string; code: number | null; recipients: string[] };
  complaint?: { message: string; recipients: string[] };
  delivery?: { message: string; recipients: string[] };
  click?: { link: string };
  [extra: string]: unknown;
}

export interface VerifyWebhookOptions {
  /** Reject timestamps further than this from now. Default 300 seconds. */
  toleranceSeconds?: number;
  /** Override "now" (unix seconds), mainly for replaying stored deliveries. */
  now?: number;
}

// ------------------------------------------------------------------ auth

export interface MagicLinkRequest {
  email: string;
  /** Must be on the project's allowed redirect origins. */
  redirect_to?: string;
  redirectTo?: string;
  /** Project slug. */
  project: string;
}

export interface MagicLinkResponse {
  ok: true;
  message: string;
  expires_in: number;
}

export interface OtpRequest {
  email: string;
  project: string;
}

export interface OtpResponse extends MagicLinkResponse {
  max_attempts: number;
}

export interface OtpVerifyRequest {
  email: string;
  project: string;
  code: string;
}

export interface AuthUser {
  id: string;
  email: string;
  email_verified_at: string | null;
}

export type AuthPurpose = "magic_link" | "otp" | "email_verify" | "password_reset";

export interface Session {
  access_token: string;
  token_type: "Bearer";
  expires_in: number;
  purpose: AuthPurpose;
  user: AuthUser;
  /** Only on `verifyMagicLink`. */
  redirect_to?: string | null;
}

export interface JwtClaims {
  iss: string;
  sub: string;
  aud: string;
  email: string;
  email_verified: boolean;
  project: string;
  purpose: AuthPurpose;
  iat: number;
  exp: number;
  jti: string;
}

export interface VerifyTokenRequest {
  token: string;
  audience?: string;
}

export interface VerifyTokenResponse {
  valid: true;
  claims: JwtClaims;
  expires_in: number;
}

export interface Jwk {
  kty: "OKP";
  crv: "Ed25519";
  alg?: "EdDSA";
  use?: "sig";
  kid: string;
  x: string;
}

export interface Jwks {
  keys: Jwk[];
}

export interface VerifyJwtOptions {
  /** Usually `${baseUrl}/.well-known/jwks.json`. */
  jwksUrl: string;
  /** Required `aud` claim (the project's `jwt_audience`, defaults to its slug). */
  audience?: string;
  /** Required `iss` claim. Default: not checked. */
  issuer?: string;
  /** Clock tolerance in seconds, default 60. */
  leewaySeconds?: number;
  /** Custom fetch (tests, edge runtimes with bound fetch). */
  fetch?: typeof fetch;
  /** Override "now" (unix seconds). */
  now?: number;
}

export interface AuthProject {
  id: string;
  slug: string;
  app_name: string;
  from_address: string;
  jwt_audience: string;
  allowed_redirect_origins: string[];
  subject_overrides: Record<string, string>;
  created_at: string;
  updated_at: string;
}

export interface CreateAuthProjectRequest {
  slug: string;
  app_name: string;
  from_address: string;
  jwt_audience?: string;
  allowed_redirect_origins?: string[];
  subject_overrides?: Partial<Record<AuthPurpose, string>>;
}

export type UpdateAuthProjectRequest = Partial<Omit<CreateAuthProjectRequest, "slug">>;
