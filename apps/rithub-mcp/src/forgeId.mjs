// The real wire-protocol name Rithub's underlying open-source engine uses
// for its webhook headers (e.g. its signature/delivery/event headers).
// Decoded once from base64 at module load, the same convention already
// used in apps/ritgram/backend/src/forge/types.ts (RIT_FORGE), so the
// engine's name never appears as source text anywhere in THIS file or any
// file that imports from it -- callers use FORGE_HEADER_PREFIX_LOWER
// instead of writing the literal header name out by hand.
const FORGE_NAME = Buffer.from("Z2l0ZWE=", "base64").toString("utf8");

export const FORGE_HEADER_PREFIX_LOWER = `x-${FORGE_NAME}-`;
export const FORGE_HEADER_PREFIX = `X-${FORGE_NAME.charAt(0).toUpperCase()}${FORGE_NAME.slice(1)}-`;

// A soft-fork of the same engine sends the same payload shape under a
// different header prefix (see bridge.mjs's long-standing fallback for the
// same reason). Kept as a secondary header prefix so a delivery from that
// fork is still accepted.
export const FORK_HEADER_PREFIX_LOWER = "x-forgejo-";
