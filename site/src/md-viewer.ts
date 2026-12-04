/**
 * md-viewer.ts: full-fidelity GitHub-flavoured Markdown viewer for the Hertzscape Pages docs hub.
 *
 * Renders what github.com renders: GFM tables, task lists, strikethrough, autolinks,
 * heading anchors (GitHub slugs), footnotes, alerts (> [!NOTE]), syntax-highlighted code,
 * Mermaid diagrams, KaTeX math ($…$, $$…$$), YAML front matter as a table, and sanitized raw
 * HTML (<details>, <kbd>, <sup>, <img width>, <picture>). Every document gets View raw,
 * Download .md, View on GitHub and Copy Markdown controls.
 *
 * Documents are addressed by their path in the repository (`README.md`, `docs/perf.md`,
 * `specs/001-neon-spectrum/spec.md`). GitHub Pages serves only `docs/`, so files under the Pages
 * root are fetched in place and every other document is fetched from a mirror directory inside
 * the Pages root (`md/`, written by scripts/build_pages.mjs). Only documents listed in the site
 * manifest (`assets/data/site.json` → `docs[].path`) open in the viewer; other links go to GitHub.
 *
 * Host markup (docs/index.html):
 *   <section id="md-viewer" hidden data-repo="OWNER/REPO" data-branch="main" data-pages-root="docs/"
 *            data-mirror="md/" data-manifest="assets/data/site.json">
 *     <header class="md-toolbar">
 *       <span id="md-title"></span>
 *       <a id="md-raw" target="_blank" rel="noopener">View raw</a>
 *       <a id="md-download" download>Download .md</a>
 *       <a id="md-github" target="_blank" rel="noopener">View on GitHub</a>
 *       <button id="md-copy" type="button">Copy Markdown</button>
 *     </header>
 *     <nav id="md-toc" aria-label="On this page"></nav>
 *     <article id="md-body" class="markdown-body"></article>
 *   </section>
 *   Hub cards: <button data-md="docs/perf.md">Performance</button>
 *   Deep link: index.html?doc=docs%2Fperf.md#r-04
 */
import { Marked, type Tokens } from "marked";
import { gfmHeadingId, getHeadingList } from "marked-gfm-heading-id";
import markedFootnote from "marked-footnote";
import markedAlert from "marked-alert";
import { markedHighlight } from "marked-highlight";
import markedKatex from "marked-katex-extension";
import hljs from "highlight.js/lib/common"; // ~40 common languages
import DOMPurify from "dompurify";

export interface ViewerConfig {
  repo: string; // OWNER/REPO
  branch: string; // main
  pagesRoot: string; // docs/ (repo directory GitHub Pages serves)
  mirror: string; // md/ (Pages directory holding copies of documents outside pagesRoot)
}

const $ = <T extends HTMLElement>(id: string): T | null => document.getElementById(id) as T | null;

const withSlash = (s: string) => (s && !s.endsWith("/") ? s + "/" : s);

function readConfig(root: HTMLElement): ViewerConfig {
  return {
    repo: root.dataset.repo ?? "",
    branch: root.dataset.branch ?? "main",
    pagesRoot: withSlash((root.dataset.pagesRoot ?? "docs/").replace(/^\/+/, "")),
    mirror: withSlash((root.dataset.mirror ?? "md/").replace(/^\/+/, "")),
  };
}

/* ---------- paths ---------- */

/**
 * Accept only a relative .md path inside the repository: no scheme, no absolute path, no "..",
 * no backslashes or control characters. Returns the normalized repo path or null.
 */
export function normalizeDocPath(input: string | null | undefined): string | null {
  if (!input) return null;
  let p: string;
  try {
    p = decodeURIComponent(input).trim();
  } catch {
    return null;
  }
  p = p.replace(/^(\.\/)+/, "");
  if (!/\.(md|markdown)$/i.test(p)) return null;
  if (/[\\\u0000-\u001f]/.test(p) || p.includes("://") || p.startsWith("/") || /^[a-z][a-z0-9+.-]*:/i.test(p)) return null;
  const parts = p.split("/");
  if (parts.some((s) => s === ".." || s === "." || s === "")) return null;
  return p;
}

/** Resolve `href` against the directory of `basePath`; returns null when it escapes the root. */
export function resolveRelative(basePath: string, href: string): string | null {
  const stack = basePath.split("/").slice(0, -1);
  for (const part of href.split("/")) {
    if (part === "" || part === ".") continue;
    if (part === "..") {
      if (!stack.length) return null;
      stack.pop();
    } else stack.push(part);
  }
  return stack.join("/");
}

/** Pages-relative URL that serves repo path `doc` (in place under pagesRoot, else from the mirror). */
export function servedPath(doc: string, cfg: Pick<ViewerConfig, "pagesRoot" | "mirror">): string {
  return cfg.pagesRoot && doc.startsWith(cfg.pagesRoot) ? doc.slice(cfg.pagesRoot.length) : cfg.mirror + doc;
}

const isExternal = (href: string) => /^[a-z][a-z0-9+.-]*:/i.test(href) || href.startsWith("//");

/* ---------- Markdown pipeline ---------- */

function escapeHtml(s: string): string {
  return s.replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);
}

/** Split YAML front matter off; GitHub shows it as a table, so do the same (flat keys only). */
export function splitFrontMatter(src: string): { meta: [string, string][]; body: string } {
  const m = /^---\r?\n([\s\S]*?)\r?\n---\r?\n?/.exec(src);
  if (!m) return { meta: [], body: src };
  const meta: [string, string][] = [];
  for (const line of m[1].split(/\r?\n/)) {
    const kv = /^([A-Za-z0-9_.-]+):\s*(.*)$/.exec(line);
    if (kv) meta.push([kv[1], kv[2]]);
    else if (meta.length && line.trim()) meta[meta.length - 1][1] += " " + line.trim();
  }
  return { meta, body: src.slice(m[0].length) };
}

function buildMarked(): Marked {
  const md = new Marked(
    markedHighlight({
      emptyLangClass: "hljs",
      langPrefix: "hljs language-",
      highlight(code, lang) {
        if (lang === "mermaid") return code; // rendered later by Mermaid; leave untouched
        const language = hljs.getLanguage(lang) ? lang : "plaintext";
        return hljs.highlight(code, { language }).value;
      },
    }),
  );
  md.use({ gfm: true, breaks: false });
  md.use(gfmHeadingId());
  md.use(markedFootnote());
  md.use(markedAlert());
  md.use(markedKatex({ throwOnError: false, nonStandard: false }));
  md.use({
    renderer: {
      code(token: Tokens.Code): string | false {
        if ((token.lang ?? "").trim() === "mermaid") {
          return `<pre class="mermaid">${escapeHtml(token.text)}</pre>\n`;
        }
        return false; // fall through to marked-highlight
      },
    },
  });
  return md;
}

const marked = buildMarked();

/** Markdown → sanitized HTML string. Pure; unit-testable with jsdom. */
export function renderMarkdown(src: string): string {
  const { meta, body } = splitFrontMatter(src);
  let html = marked.parse(body, { async: false }) as string;
  if (meta.length) {
    const rows = meta.map(([k, v]) => `<tr><th>${escapeHtml(k)}</th><td>${escapeHtml(v)}</td></tr>`).join("");
    html = `<table class="front-matter"><tbody>${rows}</tbody></table>\n` + html;
  }
  return DOMPurify.sanitize(html, {
    USE_PROFILES: { html: true, svg: true, mathMl: true }, // alerts use SVG icons; KaTeX emits MathML
    ADD_TAGS: ["details", "summary", "picture", "source", "kbd", "samp", "var"],
    ADD_ATTR: ["align", "open", "srcset", "media", "data-footnotes", "data-footnote-ref", "data-footnote-backref", "aria-hidden", "aria-label"],
    FORBID_TAGS: ["style", "form", "iframe", "object", "embed"],
  });
}

/* ---------- DOM post-processing ---------- */

const looksLikeDir = (p: string) => p === "" || p.endsWith("/") || !/\.[A-Za-z0-9]+$/.test(p.split("/").pop() ?? "");

function rewriteLinks(
  body: HTMLElement,
  docPath: string,
  cfg: ViewerConfig,
  allowed: (p: string) => boolean,
  open: (p: string, hash?: string) => void,
) {
  const gh = (kind: "blob" | "tree", p: string) => (cfg.repo ? `https://github.com/${cfg.repo}/${kind}/${cfg.branch}/${p}` : "");
  body.querySelectorAll<HTMLAnchorElement>("a[href]").forEach((a) => {
    const href = a.getAttribute("href") ?? "";
    if (href.startsWith("#")) {
      a.addEventListener("click", (ev) => {
        ev.preventDefault();
        scrollToAnchor(href.slice(1));
        history.replaceState(null, "", `?doc=${encodeURIComponent(docPath)}${href}`);
      });
      return;
    }
    if (isExternal(href)) {
      if (/^https?:/i.test(href)) Object.assign(a, { target: "_blank", rel: "noopener noreferrer" });
      return;
    }
    const [pathPart, hash] = href.split("#", 2);
    const resolved = resolveRelative(docPath, pathPart);
    const suffix = hash ? "#" + hash : "";
    if (resolved === null) {
      a.removeAttribute("href"); // escapes the repository: nothing sensible to link to
      return;
    }
    const doc = normalizeDocPath(resolved);
    if (doc && allowed(doc)) {
      a.href = `?doc=${encodeURIComponent(doc)}${suffix}`;
      a.addEventListener("click", (ev) => {
        ev.preventDefault();
        open(doc, hash);
      });
    } else if (!doc && cfg.pagesRoot && resolved.startsWith(cfg.pagesRoot) && !looksLikeDir(resolved)) {
      a.href = resolved.slice(cfg.pagesRoot.length) + suffix; // a file Pages serves (image, svg, d2)
    } else if (cfg.repo) {
      a.href = gh(looksLikeDir(resolved) ? "tree" : "blob", resolved.replace(/\/$/, "")) + suffix;
      Object.assign(a, { target: "_blank", rel: "noopener noreferrer" });
    }
  });
  // Relative images/sources are relative to the .md file, not to index.html.
  body.querySelectorAll<HTMLImageElement | HTMLSourceElement>("img[src], source[srcset]").forEach((el) => {
    const attr = el.tagName === "IMG" ? "src" : "srcset";
    const v = el.getAttribute(attr) ?? "";
    if (!v || isExternal(v) || v.startsWith("data:")) return;
    const r = resolveRelative(docPath, v);
    if (r === null) el.removeAttribute(attr);
    else if (cfg.pagesRoot && r.startsWith(cfg.pagesRoot)) el.setAttribute(attr, r.slice(cfg.pagesRoot.length));
    else if (cfg.repo) el.setAttribute(attr, `https://raw.githubusercontent.com/${cfg.repo}/${cfg.branch}/${r}`);
    if (el instanceof HTMLImageElement) el.loading = "lazy";
  });
}

function addCopyButtons(body: HTMLElement) {
  body.querySelectorAll<HTMLPreElement>("pre:not(.mermaid)").forEach((pre) => {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "md-copy-code";
    btn.textContent = "Copy";
    btn.addEventListener("click", async () => {
      await navigator.clipboard.writeText(pre.querySelector("code")?.textContent ?? pre.textContent ?? "");
      btn.textContent = "Copied";
      setTimeout(() => (btn.textContent = "Copy"), 1200);
    });
    pre.prepend(btn);
  });
}

async function renderMermaid(body: HTMLElement) {
  const nodes = body.querySelectorAll<HTMLElement>("pre.mermaid");
  if (!nodes.length) return;
  const { default: mermaid } = await import("mermaid"); // lazy: only when a doc has diagrams
  mermaid.initialize({ startOnLoad: false, securityLevel: "strict", theme: "dark" });
  try {
    await mermaid.run({ nodes: Array.from(nodes) });
  } catch (err) {
    console.warn("mermaid:", err); // a bad diagram shows its source and an error; it must not blank the page
  }
}

function buildToc(toc: HTMLElement | null) {
  if (!toc) return;
  const items = getHeadingList().filter((h) => h.level >= 2 && h.level <= 3);
  toc.hidden = items.length < 3;
  toc.innerHTML = items
    .map((h) => `<a class="toc-h${h.level}" href="#${escapeHtml(h.id)}">${escapeHtml(h.raw)}</a>`)
    .join("");
  toc.querySelectorAll("a").forEach((a) =>
    a.addEventListener("click", (ev) => {
      ev.preventDefault();
      scrollToAnchor(a.getAttribute("href")!.slice(1));
    }),
  );
}

function scrollToAnchor(id: string) {
  let key = id;
  try {
    key = decodeURIComponent(id);
  } catch {
    /* keep raw */
  }
  const el = document.getElementById(key) ?? document.getElementById("user-content-" + key);
  el?.scrollIntoView({ behavior: matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth", block: "start" });
}

async function loadManifest(url: string | undefined): Promise<Set<string> | null> {
  if (!url) return null;
  try {
    const res = await fetch(url, { cache: "no-cache" });
    if (!res.ok) return null;
    const data = (await res.json()) as { docs?: { path?: unknown }[] };
    const paths = (data.docs ?? []).map((d) => d.path).filter((p): p is string => typeof p === "string");
    return new Set(paths);
  } catch {
    return null;
  }
}

/* ---------- viewer ---------- */

export async function initViewer(): Promise<void> {
  const root = $("md-viewer");
  const body = $("md-body");
  if (!root || !body) return;
  const cfg = readConfig(root);
  const manifest = await loadManifest(root.dataset.manifest);
  // With a manifest only listed documents open; without one (manifest missing) any normalized path does.
  const allowed = (p: string) => (manifest ? manifest.has(p) : true);
  const baseTitle = document.title;
  let currentSource = "";

  async function openDoc(input: string, hash?: string, push = true) {
    const doc = normalizeDocPath(input);
    if (!doc || !allowed(doc)) {
      root!.hidden = true;
      return;
    }
    const name = doc.split("/").pop()!;
    const served = servedPath(doc, cfg);
    const rawUrl = cfg.repo ? `https://raw.githubusercontent.com/${cfg.repo}/${cfg.branch}/${doc}` : served;
    $("md-title")!.textContent = doc;
    Object.assign($<HTMLAnchorElement>("md-raw") ?? {}, { href: rawUrl });
    const dl = $<HTMLAnchorElement>("md-download");
    if (dl) {
      dl.href = served;
      dl.download = name;
    }
    const gh = $<HTMLAnchorElement>("md-github");
    if (gh) {
      gh.href = cfg.repo ? `https://github.com/${cfg.repo}/blob/${cfg.branch}/${doc}` : served;
      gh.hidden = !cfg.repo;
    }

    root!.hidden = false;
    root!.setAttribute("aria-busy", "true");
    body!.innerHTML = `<p class="md-status">Loading <code>${escapeHtml(doc)}</code>…</p>`;
    if (push) history.pushState({ doc }, "", `?doc=${encodeURIComponent(doc)}${hash ? "#" + hash : ""}`);
    try {
      const res = await fetch(served, { cache: "no-cache" });
      if (!res.ok) throw new Error(`${res.status} ${res.statusText}`);
      currentSource = await res.text();
      body!.innerHTML = renderMarkdown(currentSource);
      rewriteLinks(body!, doc, cfg, allowed, (p, h) => openDoc(p, h));
      addCopyButtons(body!);
      buildToc($("md-toc"));
      document.title = `${name} · ${baseTitle}`;
      await renderMermaid(body!);
      if (hash) scrollToAnchor(hash);
      else root!.scrollIntoView({ block: "start" });
    } catch (err) {
      body!.innerHTML = `<p class="md-status md-error">Could not load <code>${escapeHtml(doc)}</code>: ${escapeHtml(String(err))}. <a href="${escapeHtml(rawUrl)}">Open the raw file</a>.</p>`;
    } finally {
      root!.removeAttribute("aria-busy");
    }
  }

  $("md-copy")?.addEventListener("click", () => navigator.clipboard.writeText(currentSource));
  $("md-close")?.addEventListener("click", () => {
    root.hidden = true;
    document.title = baseTitle;
    history.pushState(null, "", location.pathname + "#docs");
    document.getElementById("docs")?.scrollIntoView({ block: "start" });
  });
  document.addEventListener("click", (ev) => {
    const el = (ev.target as HTMLElement | null)?.closest<HTMLElement>("[data-md]");
    if (!el) return;
    ev.preventDefault();
    openDoc(el.dataset.md!);
  });
  const fromUrl = () => {
    const q = new URLSearchParams(location.search).get("doc");
    if (q) openDoc(q, location.hash.slice(1) || undefined, false);
    else {
      root.hidden = true;
      document.title = baseTitle;
    }
  };
  addEventListener("popstate", fromUrl);
  root.dataset.ready = "1";
  fromUrl();
}

if (typeof document !== "undefined") {
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", () => void initViewer());
  else void initViewer();
}
