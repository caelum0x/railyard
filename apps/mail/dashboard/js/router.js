// Hash router: "#/emails/abc" -> { name: "emails", id: "abc", query: {} }.

const routes = new Map();

export const route = (name, handler) => routes.set(name, handler);

export function parse(hash = location.hash) {
  const raw = hash.replace(/^#\/?/, "");
  const [pathPart, queryPart = ""] = raw.split("?");
  const [name = "", id = "", sub = ""] = pathPart.split("/").map(decodeURIComponent);
  return { name, id, sub, query: Object.fromEntries(new URLSearchParams(queryPart)) };
}

export const navigate = (path) => {
  if (location.hash === `#${path}`) window.dispatchEvent(new HashChangeEvent("hashchange"));
  else location.hash = path;
};

export const handler = (name) => routes.get(name) || null;
