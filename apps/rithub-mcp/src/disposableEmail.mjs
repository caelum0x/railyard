// Disposable-domain policy for the email-verified `rit signup --email`
// path (RIT-SIGN, 2026-12-03). Same small, well-known temp-mail domain set
// gtm/outbound/lead-supply/lib/verify-email.mjs already uses for lead
// verification (not imported directly -- that file lives outside this
// repo's package boundary -- kept in sync by hand, same list).
//
// Public callers get every domain below rejected: a disposable mailbox
// proves nothing about who's signing up, and the proof-of-work path
// (`rit signup` with no --email, or `rit init`) is the right tool for a
// caller with no real mailbox anyway. Our own QA needs mail.tm to keep
// working though (owner standing rule: "QA/test mail -> mail.tm ONLY") --
// rather than a public bypass (which would just un-block the thing this
// policy exists to block), a request carrying the exact
// AGENT_SIGNUP_QA_SECRET value in an `x-rithub-qa-secret` header skips
// this check entirely. No secret configured -> the header can never
// match -> no bypass exists in that deployment.
const DISPOSABLE_DOMAINS = new Set([
  "mailinator.com", "10minutemail.com", "guerrillamail.com", "tempmail.com", "temp-mail.org",
  "yopmail.com", "trashmail.com", "getnada.com", "maildrop.cc", "mail.tm", "sharklasers.com",
  "dispostable.com", "fakeinbox.com", "throwawaymail.com",
  // mail.tm's actual current receiving domain (confirmed live, 2026-12-03
  // via GET https://api.mail.tm/domains) -- the literal "mail.tm" string
  // above is mail.tm's own brand name, not the domain real addresses use
  // today; apps/rithub-server/scripts/first-repo-onboarding-mail.mjs's
  // own `qaEmailHosts` list already tracks this same rotation.
  "euploading.com",
]);

export function emailDomain(email) {
  return String(email || "").trim().toLowerCase().split("@")[1] || "";
}

export function isDisposableDomain(email) {
  return DISPOSABLE_DOMAINS.has(emailDomain(email));
}

/** `req`'s QA-bypass header, compared against the server's own secret (constant-time-ish via a length+content check is overkill for a single shared secret header; a plain === match is the same model `rithub-lifecycle`'s own admin endpoints already use). */
export function hasQaBypass(headerValue) {
  const secret = process.env.AGENT_SIGNUP_QA_SECRET;
  return Boolean(secret) && headerValue === secret;
}
