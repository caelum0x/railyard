// Proof-of-work solver for `rithub init`'s signup challenge. Mirrors the
// server side (apps/rithub-mcp/src/agentSignup.mjs: sha256(challenge +
// ":" + nonce) needs `bits` leading zero bits) -- kept as two small,
// independently readable implementations rather than a shared package,
// the same choice edge-repos/scribase-cli/src/cli/pow.ts made for its own
// client/server split.
import { createHash } from "node:crypto";

function leadingZeroBits(buf) {
  let bits = 0;
  for (const byte of buf) {
    if (byte === 0) {
      bits += 8;
      continue;
    }
    let b = byte;
    while ((b & 0x80) === 0) {
      bits += 1;
      b <<= 1;
    }
    break;
  }
  return bits;
}

/** Finds a nonce for `challenge` at `bits` difficulty. 18 bits is ~2^18 hashes, well under a second on any modern CPU; this throws rather than spin forever if something is misconfigured (e.g. bits absurdly high). */
export function solveChallenge(challenge, bits, { maxAttempts = 20_000_000 } = {}) {
  for (let i = 0; i < maxAttempts; i++) {
    const nonce = i.toString(36);
    const hash = createHash("sha256").update(`${challenge}:${nonce}`).digest();
    if (leadingZeroBits(hash) >= bits) return nonce;
  }
  throw new Error(`could not solve the ${bits}-bit proof-of-work challenge within ${maxAttempts} attempts`);
}
