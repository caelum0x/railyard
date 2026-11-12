import { Http, snake } from "./http";
import { verifyJwt } from "./jwt";
import type {
  AuthProject,
  CreateAuthProjectRequest,
  JwtClaims,
  Jwks,
  MagicLinkRequest,
  MagicLinkResponse,
  OtpRequest,
  OtpResponse,
  OtpVerifyRequest,
  RequestOptions,
  Result,
  Session,
  UpdateAuthProjectRequest,
  VerifyJwtOptions,
  VerifyTokenRequest,
  VerifyTokenResponse,
} from "./types";

const ALIASES = { redirectTo: "redirect_to" };

/**
 * Passwordless login: magic links, one-time codes, email verification and
 * password reset. These endpoints need no API key; they are called from your
 * app's backend (or browser) with the project slug.
 */
export class Auth {
  readonly admin: AuthAdmin;

  constructor(private readonly http: Http) {
    this.admin = new AuthAdmin(http);
  }

  /** `GET /.well-known/jwks.json` URL for this base URL. */
  get jwksUrl(): string {
    return `${this.http.baseUrl}/.well-known/jwks.json`;
  }

  /** `POST /auth/magic-link`: always 200 once the request is well-formed. */
  sendMagicLink(payload: MagicLinkRequest, options?: RequestOptions): Promise<Result<MagicLinkResponse>> {
    return this.http.post<MagicLinkResponse>("/auth/magic-link", snake(payload as unknown as Record<string, unknown>, ALIASES), options, "none");
  }

  /** `POST /auth/email-verification`: same body as a magic link. */
  sendEmailVerification(payload: MagicLinkRequest, options?: RequestOptions): Promise<Result<MagicLinkResponse>> {
    return this.http.post<MagicLinkResponse>("/auth/email-verification", snake(payload as unknown as Record<string, unknown>, ALIASES), options, "none");
  }

  /** `POST /auth/password-reset`: resulting JWT carries `purpose: "password_reset"`. */
  sendPasswordReset(payload: MagicLinkRequest, options?: RequestOptions): Promise<Result<MagicLinkResponse>> {
    return this.http.post<MagicLinkResponse>("/auth/password-reset", snake(payload as unknown as Record<string, unknown>, ALIASES), options, "none");
  }

  /** `POST /auth/otp`: emails a 6-digit code. */
  sendOtp(payload: OtpRequest, options?: RequestOptions): Promise<Result<OtpResponse>> {
    return this.http.post<OtpResponse>("/auth/otp", payload, options, "none");
  }

  /** `POST /auth/otp/verify`: redeems the code for a session. */
  verifyOtp(payload: OtpVerifyRequest, options?: RequestOptions): Promise<Result<Session>> {
    return this.http.post<Session>("/auth/otp/verify", payload, options, "none");
  }

  /**
   * `GET /auth/verify?token=` with `Accept: application/json`. Use this when
   * your own page receives the link and wants the session as JSON instead of
   * letting the browser follow the redirect.
   */
  verifyMagicLink(token: string, options?: RequestOptions): Promise<Result<Session>> {
    return this.http.get<Session>(`/auth/verify?token=${encodeURIComponent(token)}`, options, "none");
  }

  /** `POST /auth/token/verify`: server-side check for apps without a JWT library. */
  verifyToken(payload: VerifyTokenRequest, options?: RequestOptions): Promise<Result<VerifyTokenResponse>> {
    return this.http.post<VerifyTokenResponse>("/auth/token/verify", payload, options, "none");
  }

  /** `GET /.well-known/jwks.json` */
  jwks(options?: RequestOptions): Promise<Result<Jwks>> {
    return this.http.get<Jwks>("/.well-known/jwks.json", options, "none");
  }

  /** Verify a session JWT locally with WebCrypto Ed25519 against this service's JWKS. */
  verifyJwt(token: string, options: Omit<VerifyJwtOptions, "jwksUrl"> & { jwksUrl?: string } = {}): Promise<JwtClaims> {
    return verifyJwt(token, { ...options, jwksUrl: options.jwksUrl ?? this.jwksUrl });
  }
}

/** `/auth/admin/projects`, guarded by `AUTH_ADMIN_TOKEN` (pass `adminToken` to the client). */
export class AuthAdmin {
  constructor(private readonly http: Http) {}

  createProject(payload: CreateAuthProjectRequest, options?: RequestOptions): Promise<Result<AuthProject>> {
    return this.http.post<AuthProject>("/auth/admin/projects", payload, options, "admin");
  }

  listProjects(options?: RequestOptions): Promise<Result<AuthProject[]>> {
    return this.http.get<AuthProject[]>("/auth/admin/projects", options, "admin");
  }

  getProject(id: string, options?: RequestOptions): Promise<Result<AuthProject>> {
    return this.http.get<AuthProject>(`/auth/admin/projects/${encodeURIComponent(id)}`, options, "admin");
  }

  updateProject(id: string, payload: UpdateAuthProjectRequest, options?: RequestOptions): Promise<Result<AuthProject>> {
    return this.http.patch<AuthProject>(`/auth/admin/projects/${encodeURIComponent(id)}`, payload, options, "admin");
  }
}
