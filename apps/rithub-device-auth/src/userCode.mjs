// An 8-character, human-typeable device code: "XXXX-XXXX", excluding
// visually ambiguous characters (0/O, 1/I/L) so a person reading it off
// one screen and typing it into another never has to guess which
// character they're looking at.
import crypto from "node:crypto";

const ALPHABET = "ABCDEFGHJKMNPQRSTUVWXYZ23456789"; // no 0/O, 1/I/L

export function newUserCode() {
  const bytes = crypto.randomBytes(8);
  let out = "";
  for (let i = 0; i < 8; i++) {
    out += ALPHABET[bytes[i] % ALPHABET.length];
    if (i === 3) out += "-";
  }
  return out;
}

/** Normalizes user-typed input ("abcd1234", "ABCD-1234", stray spaces) to
 * the canonical "XXXX-XXXX" form used as the store key. */
export function normalizeUserCode(input) {
  const cleaned = String(input ?? "")
    .toUpperCase()
    .replace(/[^A-Z0-9]/g, "");
  if (cleaned.length !== 8) return null;
  return `${cleaned.slice(0, 4)}-${cleaned.slice(4)}`;
}
