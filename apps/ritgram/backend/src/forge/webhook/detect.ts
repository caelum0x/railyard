import crypto from 'crypto';
import { IncomingHttpHeaders } from 'http';
import {
  ForgeKind,
  RIT_FORGE,
  RIT_FORGE_HEADER_PREFIX,
  RIT_FORGE_HEADER_PREFIX_LOWER as RIT_HDR,
} from '../types';
import { ForgeWebhookEnvelope } from './types';

/**
 * Header schemes, verified against upstream source (not assumed):
 *
 * GitHub  — X-GitHub-Event, X-GitHub-Delivery, X-Hub-Signature-256: "sha256=<hex>"
 *
 * Rithub's forge engine (services/webhook/deliver.go, release branch):
 *   <RIT_HDR>Delivery, <RIT_HDR>Event, <RIT_HDR>Event-Type,
 *   <RIT_HDR>Signature: "<hex>"            <- raw hex, NO "sha256=" prefix
 *   plus compat copies: X-Gogs-*, X-Hub-Signature ("sha1=<hex>"),
 *   X-Hub-Signature-256 ("sha256=<hex>"), X-GitHub-Delivery/Event/Event-Type.
 *
 * Because the engine ALSO sends X-GitHub-* headers, it must be detected first.
 * The HMAC is over the exact request bytes; the engine pretty-prints its JSON
 * (json.MarshalIndent) so re-serialising req.body would never match — callers
 * must hand us the raw body buffer.
 */

function header(headers: IncomingHttpHeaders, name: string): string | undefined {
  const value = headers[name.toLowerCase()];
  if (Array.isArray(value)) return value[0];
  return value;
}

export function detectForge(headers: IncomingHttpHeaders): ForgeKind | null {
  if (header(headers, `${RIT_HDR}event`) || header(headers, `${RIT_HDR}delivery`)) return RIT_FORGE;
  if (header(headers, 'x-gogs-event')) return RIT_FORGE; // Gogs-compatible senders use the same scheme
  if (header(headers, 'x-github-event')) return 'github';
  return null;
}

/**
 * Pull event/delivery/signature out of the headers for whichever forge sent them.
 * Returns an error string instead of throwing so the middleware can 400 cleanly.
 */
export function readEnvelope(headers: IncomingHttpHeaders): ForgeWebhookEnvelope | { error: string } {
  const forge = detectForge(headers);
  if (!forge) return { error: `Missing forge webhook headers (expected X-GitHub-Event or ${RIT_HDR}event)` };

  if (forge === RIT_FORGE) {
    const event = header(headers, `${RIT_HDR}event`) ?? header(headers, 'x-gogs-event');
    const deliveryId = header(headers, `${RIT_HDR}delivery`) ?? header(headers, 'x-gogs-delivery');
    const eventType = header(headers, `${RIT_HDR}event-type`) ?? header(headers, 'x-gogs-event-type');
    // Prefer the engine's own header; fall back to the GitHub-compat one it also sends.
    const ritSig = header(headers, `${RIT_HDR}signature`) ?? header(headers, 'x-gogs-signature');
    const compatSig = header(headers, 'x-hub-signature-256');
    const signatureHeader = ritSig ? `${RIT_HDR}signature` : compatSig ? 'x-hub-signature-256' : '';
    const rawSig = ritSig ?? compatSig;
    if (!event || !deliveryId || !rawSig) {
      return { error: `Missing required engine webhook headers (${RIT_HDR}event, ${RIT_HDR}delivery, ${RIT_HDR}signature)` };
    }
    return { forge, event, eventType, deliveryId, signatureHex: stripPrefix(rawSig), signatureHeader };
  }

  const event = header(headers, 'x-github-event');
  const deliveryId = header(headers, 'x-github-delivery');
  const rawSig = header(headers, 'x-hub-signature-256');
  if (!event || !deliveryId || !rawSig) {
    return { error: 'Missing required GitHub webhook headers' };
  }
  return {
    forge,
    event,
    eventType: header(headers, 'x-github-event-type'),
    deliveryId,
    signatureHex: stripPrefix(rawSig),
    signatureHeader: 'x-hub-signature-256',
  };
}

function stripPrefix(sig: string): string {
  return sig.trim().replace(/^sha256=/i, '').toLowerCase();
}

/** HMAC-SHA256 hex of the raw request bytes — the only thing both forges sign. */
export function computeSignatureHex(rawBody: Buffer, secret: string): string {
  return crypto.createHmac('sha256', secret).update(rawBody).digest('hex');
}

export function signatureMatches(rawBody: Buffer, secret: string, presentedHex: string): boolean {
  const expected = Buffer.from(computeSignatureHex(rawBody, secret), 'utf8');
  const presented = Buffer.from(presentedHex, 'utf8');
  return expected.length === presented.length && crypto.timingSafeEqual(expected, presented);
}

/** Produce the exact header set a given forge would send — used by local delivery tests. */
export function buildSignedHeaders(
  forge: ForgeKind,
  event: string,
  deliveryId: string,
  rawBody: Buffer,
  secret: string
): Record<string, string> {
  const hex = computeSignatureHex(rawBody, secret);
  if (forge === RIT_FORGE) {
    const h = RIT_FORGE_HEADER_PREFIX;
    return {
      'Content-Type': 'application/json',
      [`${h}Delivery`]: deliveryId,
      [`${h}Event`]: event,
      [`${h}Event-Type`]: event,
      [`${h}Signature`]: hex,
      'X-Gogs-Delivery': deliveryId,
      'X-Gogs-Event': event,
      'X-Gogs-Event-Type': event,
      'X-Gogs-Signature': hex,
      'X-Hub-Signature': `sha1=${crypto.createHmac('sha1', secret).update(rawBody).digest('hex')}`,
      'X-Hub-Signature-256': `sha256=${hex}`,
      'X-GitHub-Delivery': deliveryId,
      'X-GitHub-Event': event,
      'X-GitHub-Event-Type': event,
    };
  }
  return {
    'Content-Type': 'application/json',
    'X-GitHub-Delivery': deliveryId,
    'X-GitHub-Event': event,
    'X-Hub-Signature-256': `sha256=${hex}`,
  };
}
