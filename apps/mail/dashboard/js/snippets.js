// Copy-paste code for "send your first email". Resend-compatible wire format.

import { apiBase } from "./api.js";

const base = () => apiBase() || location.origin;

export const curlSnippet = ({ key, from, to, subject }) => `curl -X POST ${base()}/emails \\
  -H "Authorization: Bearer ${key}" \\
  -H "Content-Type: application/json" \\
  -d '{
    "from": "${from}",
    "to": ["${to}"],
    "subject": "${subject}",
    "html": "<p>It works.</p>"
  }'`;

export const nodeSnippet = ({ key, from, to, subject }) => `const res = await fetch("${base()}/emails", {
  method: "POST",
  headers: {
    Authorization: "Bearer ${key}",
    "Content-Type": "application/json",
  },
  body: JSON.stringify({
    from: "${from}",
    to: ["${to}"],
    subject: "${subject}",
    html: "<p>It works.</p>",
  }),
});
console.log(await res.json()); // { id: "..." }`;

export const sdkSnippet = ({ key, from, to, subject }) => `import { Mail } from "@scribase/mail";

const mail = new Mail("${key}", { baseUrl: "${base()}" });
const { id } = await mail.emails.send({
  from: "${from}",
  to: ["${to}"],
  subject: "${subject}",
  html: "<p>It works.</p>",
});`;

export const smtpSnippet = ({ key, from }) => `host:     ${new URL(base()).hostname}
port:     587 (STARTTLS) or 465 (TLS)
user:     scribase
password: ${key}
from:     ${from}`;
