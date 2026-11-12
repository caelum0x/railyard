import { base64UrlDecodeToString, base64UrlToBytes, subtle, utf8 } from "./base64";
import type { Jwk, Jwks, JwtClaims, VerifyJwtOptions } from "./types";

const DEFAULT_LEEWAY_SECONDS = 60;
const JWKS_CACHE_TTL_MS = 5 * 60 * 1000;

export class JwtVerificationError extends Error {
  override readonly name = "JwtVerificationError";
}

interface CacheEntry {
  fetchedAt: number;
  keys: Map<string, Jwk>;
}

const jwksCache = new Map<string, CacheEntry>();

async function loadJwks(url: string, fetchImpl: typeof fetch, forceRefresh: boolean): Promise<Map<string, Jwk>> {
  const cached = jwksCache.get(url);
  if (cached && !forceRefresh && Date.now() - cached.fetchedAt < JWKS_CACHE_TTL_MS) return cached.keys;
  const response = await fetchImpl(url, { headers: { accept: "application/json" } });
  if (!response.ok) throw new JwtVerificationError(`JWKS fetch failed with HTTP ${response.status}.`);
  const body = (await response.json()) as Jwks;
  const keys = new Map<string, Jwk>();
  for (const key of body.keys ?? []) {
    if (key.kty === "OKP" && key.crv === "Ed25519" && key.kid && key.x) keys.set(key.kid, key);
  }
  jwksCache.set(url, { fetchedAt: Date.now(), keys });
  return keys;
}

async function findKey(kid: string, options: VerifyJwtOptions): Promise<Jwk> {
  const fetchImpl = options.fetch ?? globalThis.fetch;
  const keys = await loadJwks(options.jwksUrl, fetchImpl, false);
  const hit = keys.get(kid) ?? (await loadJwks(options.jwksUrl, fetchImpl, true)).get(kid);
  if (!hit) throw new JwtVerificationError(`Unknown signing key "${kid}".`);
  return hit;
}

async function importEd25519(jwk: Jwk): Promise<CryptoKey> {
  const crypto = await subtle();
  return crypto.importKey("jwk", { kty: "OKP", crv: "Ed25519", x: jwk.x }, { name: "Ed25519" }, false, ["verify"]);
}

/**
 * Verify a Scribase Mail session JWT (EdDSA / Ed25519) against the service's
 * JWKS using WebCrypto. Checks signature, `exp`, `iat`, and optionally
 * `aud` and `iss`. Returns the claims or throws `JwtVerificationError`.
 */
export async function verifyJwt(token: string, options: VerifyJwtOptions): Promise<JwtClaims> {
  const parts = token.trim().split(".");
  if (parts.length !== 3 || parts.some((p) => p.length === 0)) throw new JwtVerificationError("Malformed token.");
  const [headerB64, payloadB64, signatureB64] = parts as [string, string, string];

  let header: { alg?: string; kid?: string };
  let claims: JwtClaims;
  try {
    header = JSON.parse(base64UrlDecodeToString(headerB64));
    claims = JSON.parse(base64UrlDecodeToString(payloadB64));
  } catch {
    throw new JwtVerificationError("Malformed token.");
  }
  if (header.alg !== "EdDSA") throw new JwtVerificationError(`Unsupported algorithm "${header.alg}".`);
  if (!header.kid) throw new JwtVerificationError("Token has no kid.");

  const jwk = await findKey(header.kid, options);
  const key = await importEd25519(jwk);
  const crypto = await subtle();
  const ok = await crypto.verify({ name: "Ed25519" }, key, base64UrlToBytes(signatureB64), utf8.encode(`${headerB64}.${payloadB64}`));
  if (!ok) throw new JwtVerificationError("Invalid signature.");

  const now = options.now ?? Math.floor(Date.now() / 1000);
  const leeway = options.leewaySeconds ?? DEFAULT_LEEWAY_SECONDS;
  if (typeof claims.exp !== "number" || claims.exp <= now - leeway) throw new JwtVerificationError("Token expired.");
  if (typeof claims.iat === "number" && claims.iat > now + leeway) throw new JwtVerificationError("Token not yet valid.");
  if (options.audience !== undefined && claims.aud !== options.audience) throw new JwtVerificationError("Audience mismatch.");
  if (options.issuer !== undefined && claims.iss !== options.issuer) throw new JwtVerificationError("Issuer mismatch.");
  return claims;
}

/** Decode claims without verifying. Only for logging or routing, never for trust. */
export function decodeJwt(token: string): JwtClaims {
  const payload = token.split(".")[1];
  if (!payload) throw new JwtVerificationError("Malformed token.");
  return JSON.parse(base64UrlDecodeToString(payload)) as JwtClaims;
}
