#!/usr/bin/env node
// Builds the Scribase Mail docs: content/*.md -> dist/ as static HTML.
// Zero dependencies. Markdown subset: headings, paragraphs, fenced code,
// tables, lists, blockquotes, inline code / links / bold / italics.
//
//   node build.mjs                      # canonical base https://scribase.com/docs/mail/
//   DOCS_BASE_URL=https://x/y/ node build.mjs
import { mkdir, readdir, readFile, rm, writeFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const CONTENT = join(here, "content");
const DIST = join(here, "dist");
const BASE_URL = (process.env.DOCS_BASE_URL ?? "https://scribase.com/docs/mail/").replace(/\/?$/, "/");
const SITE_NAME = "Scribase Mail docs";

// ------------------------------------------------------------ front matter

function parseFrontMatter(source) {
  const match = source.match(/^---\n([\s\S]*?)\n---\n/);
  if (!match) return { meta: {}, body: source };
  const meta = {};
  for (const line of match[1].split("\n")) {
    const idx = line.indexOf(":");
    if (idx > 0) meta[line.slice(0, idx).trim()] = line.slice(idx + 1).trim().replace(/^"|"$/g, "");
  }
  return { meta, body: source.slice(match[0].length) };
}

// --------------------------------------------------------------- markdown

const escapeHtml = (s) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");

function inline(text) {
  const codes = [];
  let out = text.replace(/`([^`]+)`/g, (_, c) => `\u0000${codes.push(`<code>${escapeHtml(c)}</code>`) - 1}\u0000`);
  out = escapeHtml(out);
  out = out.replace(/\*\*([^*]+)\*\*/g, "<strong>$1</strong>");
  out = out.replace(/(^|[\s(])\*([^*]+)\*/g, "$1<em>$2</em>");
  out = out.replace(/\[([^\]]+)\]\(([^)\s]+)\)/g, (_, label, href) => `<a href="${href}">${label}</a>`);
  out = out.replace(/\{soon\}/g, SOON_BADGE);
  return out.replace(/\u0000(\d+)\u0000/g, (_, i) => codes[Number(i)]);
}

/** `{soon}` in content marks a feature that is documented but not yet live. */
const SOON_BADGE = '<span class="soon">available soon</span>';

const slugify = (s) => s.toLowerCase().replace(/<[^>]+>/g, "").replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "");

function renderMarkdown(body) {
  const lines = body.split("\n");
  const html = [];
  const toc = [];
  let i = 0;
  const paragraph = [];
  const flush = () => {
    if (paragraph.length) {
      html.push(`<p>${inline(paragraph.join(" "))}</p>`);
      paragraph.length = 0;
    }
  };
  while (i < lines.length) {
    const line = lines[i];
    if (line.startsWith("```")) {
      flush();
      const lang = line.slice(3).trim();
      const buf = [];
      i++;
      while (i < lines.length && !lines[i].startsWith("```")) buf.push(lines[i++]);
      i++;
      html.push(`<pre><code${lang ? ` class="language-${lang}"` : ""}>${escapeHtml(buf.join("\n"))}</code></pre>`);
      continue;
    }
    const heading = line.match(/^(#{1,4})\s+(.*)$/);
    if (heading) {
      flush();
      const level = heading[1].length;
      const text = inline(heading[2]);
      const id = slugify(heading[2].replace(/\{soon\}/g, ""));
      if (level === 2) toc.push({ id, text });
      html.push(`<h${level} id="${id}">${text}</h${level}>`);
      i++;
      continue;
    }
    if (line.startsWith("|")) {
      flush();
      const rows = [];
      while (i < lines.length && lines[i].startsWith("|")) rows.push(lines[i++]);
      const cells = (r) => r.replace(/^\||\|$/g, "").split("|").map((c) => inline(c.trim()));
      const head = cells(rows[0]);
      const bodyRows = rows.slice(2).map(cells);
      html.push(
        `<div class="table"><table><thead><tr>${head.map((c) => `<th>${c}</th>`).join("")}</tr></thead><tbody>${bodyRows
          .map((r) => `<tr>${r.map((c) => `<td>${c}</td>`).join("")}</tr>`)
          .join("")}</tbody></table></div>`,
      );
      continue;
    }
    const listItem = line.match(/^(\s*)([-*]|\d+\.)\s+(.*)$/);
    if (listItem) {
      flush();
      const ordered = /\d/.test(listItem[2]);
      const items = [];
      while (i < lines.length) {
        const m = lines[i].match(/^(\s*)([-*]|\d+\.)\s+(.*)$/);
        if (!m) break;
        items.push(inline(m[3]));
        i++;
        while (i < lines.length && /^\s{2,}\S/.test(lines[i]) && !lines[i].match(/^\s*([-*]|\d+\.)\s/)) {
          items[items.length - 1] += " " + inline(lines[i].trim());
          i++;
        }
      }
      const tag = ordered ? "ol" : "ul";
      html.push(`<${tag}>${items.map((x) => `<li>${x}</li>`).join("")}</${tag}>`);
      continue;
    }
    if (line.startsWith(">")) {
      flush();
      const buf = [];
      while (i < lines.length && lines[i].startsWith(">")) buf.push(lines[i++].replace(/^>\s?/, ""));
      html.push(`<blockquote><p>${inline(buf.join(" "))}</p></blockquote>`);
      continue;
    }
    if (line.trim() === "") {
      flush();
      i++;
      continue;
    }
    paragraph.push(line.trim());
    i++;
  }
  flush();
  return { html: html.join("\n"), toc };
}

// ----------------------------------------------------------------- layout

const CSS = `
:root{--bg:#fff;--fg:#111;--muted:#555;--line:#e5e5e5;--code:#f5f5f5;--accent:#000;--soon:#8a5a00;--soonbg:#fff6e0;--max:72rem}
*{box-sizing:border-box}
html{font:16px/1.6 system-ui,-apple-system,"Segoe UI",Roboto,Helvetica,Arial,sans-serif;color:var(--fg);background:var(--bg);-webkit-text-size-adjust:100%}
body{margin:0}
a{color:var(--accent);text-underline-offset:2px}
header.top{border-bottom:1px solid var(--line)}
header.top .in{max-width:var(--max);margin:0 auto;padding:.9rem 1.25rem;display:flex;gap:1rem;align-items:center;justify-content:space-between}
header.top .brand{font-weight:600;text-decoration:none;letter-spacing:-.01em}
header.top .brand span{color:var(--muted);font-weight:400}
header.top nav a{margin-left:1rem;color:var(--muted);text-decoration:none;font-size:.95rem}
.wrap{max-width:var(--max);margin:0 auto;padding:2rem 1.25rem;display:grid;grid-template-columns:15rem minmax(0,1fr);gap:3rem}
aside.side ol{list-style:none;margin:0;padding:0}
aside.side li{margin:.2rem 0}
aside.side a{display:block;padding:.25rem .5rem;border-radius:4px;color:var(--muted);text-decoration:none;font-size:.95rem}
aside.side a[aria-current]{color:var(--fg);background:var(--code);font-weight:600}
aside.side a:hover{color:var(--fg)}
aside.side .group{margin:1.2rem 0 .3rem;padding:0 .5rem;font-size:.75rem;text-transform:uppercase;letter-spacing:.06em;color:var(--muted)}
main{min-width:0}
main h1{font-size:2rem;line-height:1.2;letter-spacing:-.02em;margin:0 0 .5rem}
main .lede{color:var(--muted);font-size:1.1rem;margin:0 0 2rem}
main h2{font-size:1.4rem;margin:2.5rem 0 .75rem;padding-top:1.5rem;border-top:1px solid var(--line);letter-spacing:-.01em}
main h3{font-size:1.1rem;margin:1.75rem 0 .5rem}
main h4{font-size:1rem;margin:1.25rem 0 .4rem}
code{font:.9em ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;background:var(--code);padding:.1em .35em;border-radius:4px}
pre{background:var(--code);padding:1rem;border-radius:6px;overflow:auto;line-height:1.5;border:1px solid var(--line)}
pre code{background:none;padding:0;font-size:.875rem}
.table{overflow:auto;margin:1rem 0}
table{border-collapse:collapse;width:100%;font-size:.95rem}
th,td{border:1px solid var(--line);padding:.5rem .7rem;text-align:left;vertical-align:top}
th{background:var(--code)}
blockquote{margin:1rem 0;padding:.75rem 1rem;border-left:3px solid var(--line);color:var(--muted)}
.soon{display:inline-block;font-size:.75rem;font-weight:600;color:var(--soon);background:var(--soonbg);border:1px solid #f0d9a0;border-radius:999px;padding:.05rem .55rem;vertical-align:middle;margin-left:.4rem}
nav.toc{border:1px solid var(--line);border-radius:6px;padding:.75rem 1rem;margin:0 0 2rem;font-size:.95rem}
nav.toc strong{display:block;margin-bottom:.3rem}
nav.toc a{color:var(--muted);text-decoration:none;margin-right:1rem}
footer.bottom{border-top:1px solid var(--line);margin-top:3rem}
footer.bottom .in{max-width:var(--max);margin:0 auto;padding:1.5rem 1.25rem;color:var(--muted);font-size:.9rem;display:flex;flex-wrap:wrap;gap:1rem;justify-content:space-between}
.pager{display:flex;justify-content:space-between;gap:1rem;margin-top:3rem;padding-top:1.5rem;border-top:1px solid var(--line)}
.pager a{text-decoration:none}
.pager small{display:block;color:var(--muted)}
@media (max-width:860px){.wrap{grid-template-columns:1fr;gap:1.5rem}aside.side ol{display:flex;flex-wrap:wrap;gap:.2rem}aside.side .group{display:none}header.top nav{display:none}}
@media (prefers-color-scheme:dark){:root{--bg:#0e0e0e;--fg:#f2f2f2;--muted:#a3a3a3;--line:#2a2a2a;--code:#1a1a1a;--accent:#fff;--soon:#f5c76b;--soonbg:#2a2008}th{background:#161616}pre{border-color:#2a2a2a}.soon{border-color:#5a4a1e}}
`;

const GROUPS = [
  { name: "Start", slugs: ["index", "sdk-typescript", "api-reference"] },
  { name: "Set up", slugs: ["domains-dns", "webhooks", "auth"] },
  { name: "Switch to Scribase", slugs: ["migrate-from-resend", "supabase"] },
  { name: "Plan", slugs: ["test-mode", "limits-pricing"] },
];

function pageUrl(slug) {
  return slug === "index" ? BASE_URL : `${BASE_URL}${slug}/`;
}

function layout(page, pages) {
  const order = GROUPS.flatMap((g) => g.slugs);
  const idx = order.indexOf(page.slug);
  const prev = idx > 0 ? pages.find((p) => p.slug === order[idx - 1]) : null;
  const next = idx < order.length - 1 ? pages.find((p) => p.slug === order[idx + 1]) : null;
  const sidebar = GROUPS.map(
    (g) =>
      `<div class="group">${g.name}</div><ol>${g.slugs
        .map((s) => pages.find((p) => p.slug === s))
        .filter(Boolean)
        .map((p) => `<li><a href="${pageUrl(p.slug)}"${p.slug === page.slug ? ' aria-current="page"' : ""}>${escapeHtml(p.meta.nav ?? p.meta.title)}</a></li>`)
        .join("")}</ol>`,
  ).join("");
  const toc =
    page.toc.length > 2
      ? `<nav class="toc" aria-label="On this page"><strong>On this page</strong>${page.toc.map((t) => `<a href="#${t.id}">${t.text}</a>`).join("")}</nav>`
      : "";
  const pager = `<div class="pager">${prev ? `<a href="${pageUrl(prev.slug)}"><small>Previous</small>${escapeHtml(prev.meta.title)}</a>` : "<span></span>"}${
    next ? `<a href="${pageUrl(next.slug)}" style="text-align:right"><small>Next</small>${escapeHtml(next.meta.title)}</a>` : "<span></span>"
  }</div>`;
  const jsonLd = JSON.stringify({
    "@context": "https://schema.org",
    "@type": "TechArticle",
    headline: page.meta.title,
    description: page.meta.description,
    url: pageUrl(page.slug),
    isPartOf: { "@type": "WebSite", name: SITE_NAME, url: BASE_URL },
  });
  return `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>${escapeHtml(page.meta.title)} | ${SITE_NAME}</title>
<meta name="description" content="${escapeHtml(page.meta.description ?? "")}">
<link rel="canonical" href="${pageUrl(page.slug)}">
<meta property="og:type" content="article">
<meta property="og:site_name" content="${SITE_NAME}">
<meta property="og:title" content="${escapeHtml(page.meta.title)}">
<meta property="og:description" content="${escapeHtml(page.meta.description ?? "")}">
<meta property="og:url" content="${pageUrl(page.slug)}">
<meta name="twitter:card" content="summary">
<link rel="stylesheet" href="${BASE_URL}style.css">
<script type="application/ld+json">${jsonLd}</script>
</head>
<body>
<header class="top"><div class="in"><a class="brand" href="${BASE_URL}">Scribase <span>Mail docs</span></a><nav><a href="https://scribase.com/">scribase.com</a><a href="https://scribase.com/mail">Dashboard</a><a href="https://github.com/caelum0x">GitHub</a></nav></div></header>
<div class="wrap">
<aside class="side" aria-label="Documentation">${sidebar}</aside>
<main>
<h1>${escapeHtml(page.meta.title)}</h1>
${page.meta.description ? `<p class="lede">${escapeHtml(page.meta.description)}</p>` : ""}
${toc}
${page.html}
${pager}
</main>
</div>
<footer class="bottom"><div class="in"><span>Scribase Mail is built in Rust and run by Scribase. Email for teams on Supabase, Neon or Resend: one account, one bill.</span><span><a href="${BASE_URL}sitemap.xml">Sitemap</a></span></div></footer>
</body>
</html>
`;
}

// ------------------------------------------------------------------ build

async function build() {
  await rm(DIST, { recursive: true, force: true });
  await mkdir(DIST, { recursive: true });
  const files = (await readdir(CONTENT)).filter((f) => f.endsWith(".md")).sort();
  const pages = [];
  for (const file of files) {
    const slug = file.replace(/\.md$/, "");
    const { meta, body } = parseFrontMatter(await readFile(join(CONTENT, file), "utf8"));
    if (!meta.title || !meta.description) throw new Error(`${file}: front matter needs title and description`);
    const { html, toc } = renderMarkdown(body);
    pages.push({ slug, meta, html, toc });
  }
  const known = new Set(pages.map((p) => p.slug));
  for (const slug of GROUPS.flatMap((g) => g.slugs)) if (!known.has(slug)) throw new Error(`nav references missing page ${slug}`);

  for (const page of pages) {
    const dir = page.slug === "index" ? DIST : join(DIST, page.slug);
    await mkdir(dir, { recursive: true });
    await writeFile(join(dir, "index.html"), layout(page, pages));
  }
  await writeFile(join(DIST, "style.css"), CSS.trim() + "\n");
  const today = new Date().toISOString().slice(0, 10);
  const sitemap = `<?xml version="1.0" encoding="UTF-8"?>
<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">
${pages.map((p) => `  <url><loc>${pageUrl(p.slug)}</loc><lastmod>${today}</lastmod><changefreq>weekly</changefreq><priority>${p.slug === "index" ? "1.0" : "0.8"}</priority></url>`).join("\n")}
</urlset>
`;
  await writeFile(join(DIST, "sitemap.xml"), sitemap);
  await writeFile(join(DIST, "robots.txt"), `User-agent: *\nAllow: /\nSitemap: ${BASE_URL}sitemap.xml\n`);
  console.log(`built ${pages.length} pages -> ${DIST} (canonical base ${BASE_URL})`);
}

build().catch((e) => {
  console.error(e);
  process.exit(1);
});
