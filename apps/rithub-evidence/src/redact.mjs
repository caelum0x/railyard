// Redacts obvious secrets from evidence output before it is ever written
// to disk -- task scope's explicit "redact obvious secrets in output
// before storing". Same deliberately-broad, offline, false-positive-
// tolerant stance as the Changes v1 panel's own SECRET_LINE_PATTERNS
// (apps/rithub-server/custom/templates/custom/footer.tmpl) and the
// published `git-pr-brief` CLI's lib/risk.mjs -- this flags "redact this",
// not "this is definitely a leak", and a false positive (over-redacting)
// is always the safer failure than a false negative here.
const SECRET_PATTERNS = [
  // AWS access key id.
  /AKIA[0-9A-Z]{16}/g,
  // PEM private key blocks -- redact the whole block, not just the header.
  /-----BEGIN (?:RSA |EC |OPENSSH |DSA |)PRIVATE KEY-----[\s\S]*?-----END (?:RSA |EC |OPENSSH |DSA |)PRIVATE KEY-----/g,
  // key=value / key: value shaped secrets (api key, secret, token, password).
  /\b([A-Za-z0-9_]*(?:api[_-]?key|secret|access[_-]?token|client[_-]?secret|password|passwd)[A-Za-z0-9_]*)\s*[=:]\s*["']?[^\s"']{6,}/gi,
  // GitHub-style tokens.
  /gh[pousr]_[A-Za-z0-9]{20,}/g,
  // OpenAI/Anthropic-style keys.
  /sk-[A-Za-z0-9_-]{16,}/g,
  // A bearer/basic auth header value.
  /\b(Authorization:\s*(?:Bearer|token|Basic)\s+)\S+/gi,
  // A long base64/hex-ish blob directly after the word "token"/"key"/"secret" on its own line.
  /\b(token|key|secret)\b\s*[:=]\s*[A-Za-z0-9+/_=-]{24,}/gi,
];

const REDACTED = "[redacted]";

/** Returns `{ text, redactedCount }` -- `text` with every secret-shaped
 * match replaced by a fixed marker (never a partial reveal), and how many
 * replacements were made (so a caller/test can confirm redaction ran). */
export function redactSecrets(input) {
  let text = String(input ?? "");
  let redactedCount = 0;
  for (const pattern of SECRET_PATTERNS) {
    text = text.replace(pattern, (...args) => {
      redactedCount += 1;
      // For the key=value/token: forms, keep the key name, drop the value,
      // so the evidence still reads as "DB_PASSWORD=[redacted]" rather
      // than vanishing entirely. `args` is [full, ...groups, offset, string].
      const groups = args.slice(1, -2);
      const label = groups.find((g) => typeof g === "string" && g.length && g.length < 40);
      if (!label) return REDACTED;
      const sep = /[\s:=]$/.test(label) ? "" : "=";
      return `${label}${sep}${REDACTED}`;
    });
  }
  return { text, redactedCount };
}
