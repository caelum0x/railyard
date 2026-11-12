import type { ErrorResponse, RequestOptions, Result } from "./types";

export const DEFAULT_BASE_URL = "https://mail-api.scribase.com";
export const SDK_VERSION = "0.1.0";

export interface HttpOptions {
  baseUrl: string;
  apiKey?: string;
  /** Bearer token for `/auth/admin/*`. */
  adminToken?: string;
  fetch?: typeof fetch;
  userAgent?: string;
}

/** Thin fetch wrapper that turns every outcome into `{ data, error }`. */
export class Http {
  readonly baseUrl: string;
  private readonly apiKey?: string;
  private readonly adminToken?: string;
  private readonly fetchImpl: typeof fetch;
  private readonly userAgent: string;

  constructor(options: HttpOptions) {
    this.baseUrl = options.baseUrl.replace(/\/+$/, "");
    this.apiKey = options.apiKey;
    this.adminToken = options.adminToken;
    this.fetchImpl = options.fetch ?? globalThis.fetch;
    this.userAgent = options.userAgent ?? `scribase-mail-ts/${SDK_VERSION}`;
    if (typeof this.fetchImpl !== "function") {
      throw new Error("No fetch implementation found. Pass { fetch } to ScribaseMail.");
    }
  }

  get<T>(path: string, options?: RequestOptions, auth: AuthMode = "api-key"): Promise<Result<T>> {
    return this.request<T>("GET", path, undefined, options, auth);
  }

  post<T>(path: string, body?: unknown, options?: RequestOptions, auth: AuthMode = "api-key"): Promise<Result<T>> {
    return this.request<T>("POST", path, body, options, auth);
  }

  patch<T>(path: string, body?: unknown, options?: RequestOptions, auth: AuthMode = "api-key"): Promise<Result<T>> {
    return this.request<T>("PATCH", path, body, options, auth);
  }

  delete<T>(path: string, options?: RequestOptions, auth: AuthMode = "api-key"): Promise<Result<T>> {
    return this.request<T>("DELETE", path, undefined, options, auth);
  }

  private headers(hasBody: boolean, options: RequestOptions | undefined, auth: AuthMode): Record<string, string> {
    const headers: Record<string, string> = {
      accept: "application/json",
      "user-agent": this.userAgent,
    };
    if (hasBody) headers["content-type"] = "application/json";
    if (options?.idempotencyKey) headers["idempotency-key"] = options.idempotencyKey;
    if (auth === "api-key" && this.apiKey) headers.authorization = `Bearer ${this.apiKey}`;
    if (auth === "admin" && this.adminToken) headers.authorization = `Bearer ${this.adminToken}`;
    return headers;
  }

  private async request<T>(
    method: string,
    path: string,
    body: unknown,
    options: RequestOptions | undefined,
    auth: AuthMode,
  ): Promise<Result<T>> {
    if (auth === "api-key" && !this.apiKey) {
      return failure(401, "missing_api_key", "Missing API Key. Pass it to new ScribaseMail(apiKey) or set SCRIBASE_MAIL_API_KEY.");
    }
    if (auth === "admin" && !this.adminToken) {
      return failure(401, "missing_admin_token", "Pass { adminToken } to ScribaseMail to use the auth admin API.");
    }
    const hasBody = body !== undefined;
    let response: Response;
    try {
      response = await this.fetchImpl(`${this.baseUrl}${path}`, {
        method,
        headers: this.headers(hasBody, options, auth),
        body: hasBody ? JSON.stringify(body) : undefined,
        signal: options?.signal,
      });
    } catch (cause) {
      return failure(0, "network_error", cause instanceof Error ? cause.message : String(cause));
    }
    return parseResponse<T>(response);
  }
}

export type AuthMode = "api-key" | "admin" | "none";

export function failure<T = never>(statusCode: number, name: string, message: string): Result<T> {
  return { data: null, error: { statusCode, name, message } };
}

async function parseResponse<T>(response: Response): Promise<Result<T>> {
  const text = await response.text();
  let json: unknown = null;
  if (text.length > 0) {
    try {
      json = JSON.parse(text);
    } catch {
      json = null;
    }
  }
  if (response.ok) {
    return { data: (json ?? {}) as T, error: null };
  }
  return { data: null, error: normalizeError(response.status, json, text) };
}

/**
 * The mail API answers `{ statusCode, name, message }`; the auth router
 * answers `{ error, message }`. Both become one `ErrorResponse`.
 */
function normalizeError(status: number, json: unknown, raw: string): ErrorResponse {
  const obj = typeof json === "object" && json !== null ? (json as Record<string, unknown>) : {};
  const name =
    (typeof obj.name === "string" && obj.name) ||
    (typeof obj.error === "string" && obj.error) ||
    `http_${status}`;
  const message =
    (typeof obj.message === "string" && obj.message) || (raw.length > 0 ? raw.slice(0, 500) : `HTTP ${status}`);
  const statusCode = typeof obj.statusCode === "number" ? obj.statusCode : status;
  return { statusCode, name, message };
}

/** Build a query string, skipping undefined values. */
export function query(params: Record<string, string | number | undefined>): string {
  const entries = Object.entries(params).filter((e): e is [string, string | number] => e[1] !== undefined);
  if (entries.length === 0) return "";
  return "?" + entries.map(([k, v]) => `${encodeURIComponent(k)}=${encodeURIComponent(String(v))}`).join("&");
}

/** Copy camelCase aliases onto their snake_case names; the API only reads snake_case. */
export function snake<T extends Record<string, unknown>>(input: T, aliases: Record<string, string>): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(input)) {
    if (value === undefined) continue;
    const target = aliases[key] ?? key;
    if (out[target] === undefined) out[target] = value;
  }
  return out;
}
