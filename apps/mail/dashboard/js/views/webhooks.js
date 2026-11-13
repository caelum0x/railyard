// Webhooks: add endpoint with an event picker, signing secret, recent deliveries.

import * as api from "../api.js";
import { badge, button, confirmAction, copyButton, el, errorBox, fullTime, loading, pageHead, table, toast } from "../ui.js";

export const EVENTS = [
  "email.sent", "email.delivered", "email.delivery_delayed", "email.bounced",
  "email.complained", "email.failed", "email.opened", "email.clicked", "email.suppressed",
];

function eventPicker(selected = EVENTS.slice(0, 6)) {
  const boxes = EVENTS.map((ev) => el("input", { type: "checkbox", value: ev, checked: selected.includes(ev) }));
  const grid = el("div", { style: "display:grid;grid-template-columns:repeat(3,1fr);gap:2px 14px" }, boxes.map((b) => el("label.check", b, b.value.replace("email.", "").replace(/_/g, " "))));
  const all = el("button.btn.link.small", { type: "button", onclick: () => boxes.forEach((b) => (b.checked = true)) }, "Select all");
  return { node: el("div", grid, all), value: () => boxes.filter((b) => b.checked).map((b) => b.value) };
}

const secretBox = (secret) =>
  el("div.secret", el("div", { style: "flex-basis:100%" }, el("b", "Signing secret."), " Verify webhook-id, webhook-timestamp and webhook-signature with it."), el("code", secret), copyButton(secret));

export async function webhooksView() {
  const list = el("div.card.tight");
  const msg = el("div");
  const created = el("div");
  const endpoint = el("input.input", { type: "url", placeholder: "https://api.yourapp.com/webhooks/mail", required: true });
  const picker = eventPicker();
  async function load() {
    list.replaceChildren(loading());
    try {
      const page = await api.listWebhooks();
      list.replaceChildren(table(
        ["Endpoint", "Events", "Status", "Created"],
        (page.data || []).map((w) => el("tr.click", { onclick: () => (location.hash = `#/webhooks/${w.id}`) },
          el("td.mono.trunc", w.endpoint), el("td.muted", `${(w.events || []).length} of ${EVENTS.length}`), el("td", badge(w.status)), el("td.muted", fullTime(w.created_at)))),
        "No endpoints yet. Add one to get delivery, bounce and complaint events pushed to your app."));
    } catch (e) { list.replaceChildren(errorBox(e)); }
  }
  await load();
  const form = el("form", { onsubmit: async (e) => {
      e.preventDefault(); msg.replaceChildren();
      const events = picker.value();
      if (!events.length) return msg.append(el("p.err", "Pick at least one event."));
      try {
        const w = await api.createWebhook(endpoint.value.trim(), events);
        created.replaceChildren(secretBox(w.signing_secret), el("p.help", el("a", { href: `#/webhooks/${w.id}` }, "Open endpoint")));
        endpoint.value = ""; load();
      } catch (err) { msg.append(errorBox(err)); }
    } },
    el("div.field", el("label", "Endpoint URL (HTTPS)"), endpoint),
    el("div.field", el("label", "Events"), picker.node),
    el("button.btn", { type: "submit" }, "Add endpoint"));
  return el("div", pageHead("Webhooks", "We POST signed JSON to your endpoint when an email changes state."), el("div.card", form, msg, created), list);
}

function deliveriesTable(deliveries) {
  const rows = (deliveries?.data || deliveries || []).map((d) =>
    el("tr", el("td", d.type || d.event), el("td.mono.trunc", d.email_id || ""), el("td", badge(d.status || (d.response_status >= 200 && d.response_status < 300 ? "delivered" : "failed"))), el("td.muted", d.response_status ?? ""), el("td.muted", d.attempts ?? ""), el("td.muted", fullTime(d.created_at || d.delivered_at))));
  return table(["Event", "Email", "Result", "HTTP", "Attempts", "When"], rows, "No deliveries yet.");
}

export async function webhookDetailView(ctx) {
  const w = await api.getWebhook(ctx.id);
  const deliveries = await api.webhookDeliveries(ctx.id);
  const msg = el("div");
  const picker = eventPicker(w.events || []);
  const endpoint = el("input.input", { type: "url", value: w.endpoint, required: true });
  const status = el("span", badge(w.status));
  const toggle = button(w.status === "enabled" ? "Disable" : "Enable", async (_, b) => {
    try {
      const next = w.status === "enabled" ? "disabled" : "enabled";
      await api.updateWebhook(w.id, { status: next }); w.status = next;
      status.replaceChildren(badge(next)); b.textContent = next === "enabled" ? "Disable" : "Enable"; toast("Saved");
    } catch (err) { msg.append(errorBox(err)); }
  }, "btn secondary");
  const save = button("Save changes", async () => {
    msg.replaceChildren();
    const events = picker.value();
    if (!events.length) return msg.append(el("p.err", "Pick at least one event."));
    try { await api.updateWebhook(w.id, { endpoint: endpoint.value.trim(), events }); toast("Saved"); } catch (err) { msg.append(errorBox(err)); }
  });
  const remove = button("Delete endpoint", async () => {
    if (!confirmAction("Delete this endpoint? Events stop being delivered to it.")) return;
    try { await api.deleteWebhook(w.id); location.hash = "#/webhooks"; } catch (err) { msg.append(errorBox(err)); }
  }, "btn danger");
  return el("div",
    pageHead(w.endpoint, `Created ${fullTime(w.created_at)}`, status, toggle, el("a.btn.secondary", { href: "#/webhooks" }, "Back")),
    el("div.grid2",
      el("div.card", el("h2", "Endpoint"), el("div.field", el("label", "URL"), endpoint), el("div.field", el("label", "Events"), picker.node), el("div.row", save, remove), msg),
      el("div.card", el("h2", "Signing"),
        w.signing_secret ? secretBox(w.signing_secret) : el("p.help", "Your role can see the endpoint but not its secret. Ask an owner, admin or developer."),
        el("p.help", { style: "margin-top:10px" }, "Headers on every delivery: webhook-id, webhook-timestamp, webhook-signature (v1, HMAC-SHA256 over id.timestamp.body, base64)."))),
    el("div.card", el("h2", "Recent deliveries"), deliveries === null ? el("p.help", "Delivery history is not exposed yet. Failed deliveries are retried automatically.") : deliveriesTable(deliveries)));
}
