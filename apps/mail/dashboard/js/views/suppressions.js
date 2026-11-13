// Suppressions: addresses we will not send to. Search, add, remove. The
// search filters the loaded page instantly; when the account has more rows
// than one page (1000) the same query is also run server-side (`?q=`).

import * as api from "../api.js";
import { badge, button, confirmAction, el, errorBox, fullTime, label, loading, pageHead, table, toast } from "../ui.js";

const PAGE = 1000;

export async function suppressionsView() {
  const list = el("div.card.tight");
  const msg = el("div");
  const search = el("input.input", { type: "search", placeholder: "Search address or reason", style: "max-width:320px" });
  const add = el("input.input", { type: "email", placeholder: "person@example.com", required: true });
  let rows = [];
  let serverSearch = null;

  function paint() {
    const q = search.value.trim().toLowerCase();
    if (q && rows.length >= PAGE) {
      // Too many rows for one page: ask the server (debounced) instead.
      clearTimeout(serverSearch);
      serverSearch = setTimeout(async () => {
        try { const r = (await api.listSuppressions(q)).data || []; list.replaceChildren(render(r, q)); } catch (e) { list.replaceChildren(errorBox(e)); }
      }, 250);
      return;
    }
    const shown = q ? rows.filter((s) => s.email.includes(q) || (s.reason || "").includes(q)) : rows;
    list.replaceChildren(render(shown, q));
  }
  function render(shown, q) {
    return table(
      ["Address", "Reason", "Source email", "Added", ""],
      shown.map((s) => el("tr",
        el("td", s.email),
        el("td", badge(s.reason === "manual" ? "manual" : s.reason, s.reason === "manual" ? "" : "bad"), s.detail ? el("div.small.muted", s.detail) : null),
        el("td", s.source_email_id ? el("a.mono.small", { href: `#/emails/${s.source_email_id}` }, s.source_email_id.slice(0, 8)) : el("span.faint", "-")),
        el("td.muted", fullTime(s.created_at)),
        el("td", button("Remove", async () => {
          if (!confirmAction(`Allow sending to ${s.email} again?`)) return;
          try { await api.removeSuppression(s.email); toast("Removed"); load(); } catch (err) { alert(err.message); }
        }, "btn secondary sm")))),
      q ? "No matches." : "Nothing suppressed. Hard bounces, complaints and unsubscribes land here automatically.");
  }
  async function load() {
    list.replaceChildren(loading());
    try { rows = (await api.listSuppressions()).data || []; paint(); } catch (e) { list.replaceChildren(errorBox(e)); }
  }
  search.oninput = paint;
  await load();
  const form = el("form.inline-form", { onsubmit: async (e) => {
      e.preventDefault(); msg.replaceChildren();
      try { await api.addSuppression(add.value.trim()); add.value = ""; toast("Suppressed"); load(); } catch (err) { msg.append(errorBox(err)); }
    } },
    el("div.field", el("label", "Suppress an address"), add), el("button.btn.secondary", { type: "submit" }, "Add"));
  return el("div",
    pageHead("Suppressions", "Addresses this account will not send to. Sends to them are refused with 403."),
    el("div.card", el("div.row", { style: "justify-content:space-between" }, search, form), msg),
    list);
}
