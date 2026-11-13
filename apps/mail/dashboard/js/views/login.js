// Login: email -> magic link (mail-auth). No passwords.

import * as api from "../api.js";
import { el, errorBox } from "../ui.js";

const LINK_ERRORS = {
  invalid_token: "That sign-in link expired or was already used. Request a new one below.",
};

/** @param {string|null} errorCode  `#error=` code from a failed magic link, if any. */
export function loginView(errorCode = null) {
  const email = el("input.input", { type: "email", name: "email", placeholder: "you@company.com", required: true, autocomplete: "email", autofocus: true });
  const msg = el("div");
  if (errorCode) msg.append(el("p.err", LINK_ERRORS[errorCode] || "Sign-in failed. Request a new link below."));
  const submit = el("button.btn", { type: "submit" }, "Send sign-in link");
  const form = el(
    "form",
    {
      onsubmit: async (e) => {
        e.preventDefault();
        submit.disabled = true;
        msg.replaceChildren();
        try {
          const r = await api.requestMagicLink(email.value.trim());
          const mins = Math.round((r?.expires_in || 900) / 60);
          form.replaceChildren(
            el("h1", "Check your email"),
            el("p.muted", `We sent a sign-in link to ${email.value.trim()}. It works once and expires in ${mins} minutes.`),
            el("p.small.muted", el("a", { href: "#", onclick: (ev) => { ev.preventDefault(); location.reload(); } }, "Use a different address"))
          );
        } catch (err) {
          msg.append(errorBox(err));
          submit.disabled = false;
        }
      },
    },
    el("h1", "Sign in"),
    el("p.muted", "Enter your email. We send a link, you click it. No password."),
    el("div.field", el("label", { for: "email" }, "Email"), email),
    submit,
    msg
  );
  email.id = "email";
  return el("div.center", el("div.login", el("div.brand", el("span.mark"), "Scribase Mail"), form));
}
