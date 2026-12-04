#!/usr/bin/env node
// Link checker for the GitHub Pages site: every relative src/href in docs/index.html (and in the
// demo's index.html) must resolve to a file under docs/. Also checks that every document the hub
// lists in site.json is served, and that the Markdown viewer bundle exists. Node only, no deps.
//   node scripts/check_pages_links.mjs
import { existsSync, readFileSync, statSync } from "node:fs";
import { dirname, join, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";

const DOCS = resolve(dirname(fileURLToPath(import.meta.url)), "..", "docs");
const problems = [];
let checked = 0;

function target(baseDir, ref) {
  const clean = decodeURIComponent(ref.split("#")[0].split("?")[0]);
  if (clean === "" || clean === "./") return join(baseDir, "index.html");
  let p = resolve(baseDir, clean);
  if (existsSync(p) && statSync(p).isDirectory()) p = join(p, "index.html");
  return p;
}

function checkHtml(file) {
  const html = readFileSync(file, "utf8");
  const base = dirname(file);
  for (const [, ref] of html.matchAll(/\s(?:src|href|data-full|data-orig)="([^"]*)"/g)) {
    if (/^(?:[a-z][a-z0-9+.-]*:|\/\/|#)/i.test(ref)) continue; // external, mailto:, in-page anchors
    if (ref.startsWith("?")) continue; // ?doc= deep links are checked via site.json below
    if (ref.startsWith("/")) {
      problems.push(`${rel(file)}: root-absolute path breaks under /hertzscape/: ${ref}`);
      continue;
    }
    checked++;
    const t = target(base, ref);
    if (!t.startsWith(DOCS + sep)) problems.push(`${rel(file)}: ${ref} escapes docs/`);
    else if (!existsSync(t)) problems.push(`${rel(file)}: broken link ${ref}`);
  }
}

const rel = (p) => p.slice(DOCS.length + 1) || p;

const index = join(DOCS, "index.html");
if (!existsSync(index)) problems.push("docs/index.html missing");
else checkHtml(index);
if (existsSync(join(DOCS, "demo", "index.html"))) checkHtml(join(DOCS, "demo", "index.html"));
else problems.push("docs/demo/index.html missing");
for (const f of [".nojekyll", "assets/js/md-viewer.js", "assets/js/app.js", "assets/data/site.json", "assets/logo.png", "assets/icon.svg"]) {
  checked++;
  if (!existsSync(join(DOCS, f))) problems.push(`missing ${f}`);
}

// Every hub document must be served: in place under docs/, else from the docs/md/ mirror.
const site = JSON.parse(readFileSync(join(DOCS, "assets", "data", "site.json"), "utf8"));
for (const d of site.docs) {
  checked++;
  const served = d.path.startsWith("docs/") ? d.path.slice(5) : `md/${d.path}`;
  if (!existsSync(join(DOCS, served))) problems.push(`hub doc not served: ${d.path} (expected docs/${served})`);
}
// ?doc= links written into index.html must name listed documents.
const listed = new Set(site.docs.map((d) => d.path));
for (const [, q] of readFileSync(index, "utf8").matchAll(/href="\?doc=([^"#]+)/g)) {
  checked++;
  if (!listed.has(decodeURIComponent(q))) problems.push(`index.html: ?doc=${q} is not a hub document`);
}

if (problems.length) {
  console.error(`check_pages_links: ${problems.length} problem(s)\n  ` + problems.join("\n  "));
  process.exit(1);
}
console.log(`check_pages_links: ${checked} links OK`);
