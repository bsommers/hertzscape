// Headless fidelity smoke test for the docs hub Markdown viewer (docs/assets/js/md-viewer.js).
// Serves docs/ under /hertzscape/ (like GitHub Pages) plus the fixture files in tests/fixtures,
// opens the fixture through ?doc=, and asserts every element of the coverage contract, the XSS
// and path-traversal cases, and that every real hub document renders.
//   cd site && node tests/viewer.smoke.mjs
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright";
import { startServer } from "./serve.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const docsDir = join(here, "..", "..", "docs");
const fx = join(here, "fixtures");
const FIXTURE = "docs/md-fidelity-fixture.md";

const srv = await startServer({
  root: docsDir,
  overrides: {
    "md-fidelity-fixture.md": join(fx, "md-fidelity-fixture.md"),
    "guide/intro.md": join(fx, "guide", "intro.md"),
    "img/dot.svg": join(fx, "img", "dot.svg"),
  },
});
const site = JSON.parse(readFileSync(join(docsDir, "assets", "data", "site.json"), "utf8"));

let failures = 0;
const ok = (cond, msg) => {
  if (cond) console.log(`  ok   ${msg}`);
  else {
    failures++;
    console.log(`  FAIL ${msg}`);
  }
};

const browser = await chromium.launch();
const ctx = await browser.newContext({ permissions: ["clipboard-read", "clipboard-write"] });
// The fixture documents are test-only: add them to the manifest the viewer reads.
await ctx.route("**/assets/data/site.json", (route) =>
  route.fulfill({
    contentType: "application/json",
    body: JSON.stringify({ ...site, docs: [...site.docs, { path: FIXTURE }, { path: "docs/guide/intro.md" }] }),
  }),
);
const page = await ctx.newPage();
const errors = [];
let dialogs = 0;
page.on("pageerror", (e) => errors.push(`pageerror: ${e.message}`));
page.on("console", (m) => m.type() === "error" && !m.text().startsWith("Failed to load resource") && errors.push(`console: ${m.text()}`));
// Resource failures are checked by URL: the fixture's deliberately broken <img src=x> is the only allowed 404.
page.on("response", (r) => r.status() >= 400 && !r.url().endsWith("/hertzscape/x") && errors.push(`http ${r.status()} ${r.url()}`));
page.on("dialog", (d) => {
  dialogs++;
  d.dismiss();
});

const body = page.locator("#md-body");
const count = (sel) => body.locator(sel).count();

console.log("fixture: coverage contract");
await page.goto(`${srv.url}?doc=${encodeURIComponent(FIXTURE)}`);
await page.waitForSelector("#md-body pre.mermaid svg", { timeout: 30000 });
ok((await count("table.front-matter tr")) >= 1, "front matter rendered as a table");
ok((await count("th[align], th[style]")) >= 3, "table column alignment");
ok((await count("del")) >= 1, "strikethrough");
ok((await count("kbd")) >= 2, "<kbd> kept");
ok((await count("sub")) >= 1 && (await count("sup")) >= 1, "<sub>/<sup> kept");
ok((await count("input[type=checkbox][disabled]")) === 2, "task list checkboxes");
ok((await count(".markdown-alert-warning svg")) >= 1, "> [!WARNING] alert with icon");
ok((await count("section[data-footnotes] li")) >= 1, "footnotes");
ok((await count("code.language-python span.hljs-keyword")) >= 1, "syntax highlighting");
ok((await count("pre.mermaid svg")) >= 1, "mermaid diagram rendered");
ok((await count(".katex-display")) >= 1 && (await count("math")) >= 1, "KaTeX display + MathML");
ok((await count("details summary")) >= 1, "<details>/<summary> kept");
ok((await count("button.md-copy-code")) >= 1, "code copy button");
ok((await count('a[href="https://example.com"]')) >= 1, "autolink");
ok((await body.locator("h2#tables-and-inline").count()) === 1, "GitHub heading slug");
const toc = await page.locator("#md-toc a").count();
ok(toc >= 3 && !(await page.locator("#md-toc").isHidden()), `TOC (${toc} entries)`);

console.log("fixture: XSS");
ok((await count("script")) === 0, "no <script> in output");
ok((await count("[onerror]")) === 0, "no on* handlers");
ok((await count('a[href^="javascript"]')) === 0, "no javascript: links");
ok((await page.evaluate(() => window.PWNED)) === undefined, "window.PWNED undefined");

console.log("fixture: links and images");
const img = body.locator('img[alt="dot"]');
ok((await img.getAttribute("src")) === "img/dot.svg", "image resolved against the .md directory");
await img.scrollIntoViewIfNeeded();
ok(await img.evaluate((el) => (el.complete && el.naturalWidth > 0) || new Promise((r) => { el.onload = () => r(el.naturalWidth > 0); el.onerror = () => r(false); })), "image loads");
const src = await body.locator("a", { hasText: "source" }).getAttribute("href");
ok(src === "https://github.com/bsommers/hertzscape/blob/main/src/main.rs", `../src/main.rs → GitHub blob (${src})`);
const guide = body.locator("a", { hasText: "Guide" });
ok((await guide.getAttribute("href")) === "?doc=docs%2Fguide%2Fintro.md#step-two", "relative .md link → ?doc= deep link");
ok((await page.locator("#md-raw").getAttribute("href")) === `https://raw.githubusercontent.com/bsommers/hertzscape/main/${FIXTURE}`, "View raw → raw.githubusercontent.com");
ok((await page.locator("#md-download").getAttribute("download")) === "md-fidelity-fixture.md", "Download .md has download attribute");
ok((await page.locator("#md-download").getAttribute("href")) === "md-fidelity-fixture.md", "Download .md is same-origin");
ok((await page.locator("#md-github").getAttribute("href")) === `https://github.com/bsommers/hertzscape/blob/main/${FIXTURE}`, "View on GitHub → blob URL");
await page.locator("#md-copy").click();
ok((await page.evaluate(() => navigator.clipboard.readText())).includes("# Fidelity Fixture"), "Copy Markdown copies the source");
await guide.click();
await page.waitForFunction(() => document.querySelector("#md-title")?.textContent === "docs/guide/intro.md");
await page.waitForSelector("#md-body h2#step-two");
ok(page.url().includes("?doc=docs%2Fguide%2Fintro.md#step-two"), "click opens the linked doc with its anchor");
await page.goBack();
await page.waitForFunction((f) => document.querySelector("#md-title")?.textContent === f, FIXTURE);
await page.waitForSelector("#md-body h1");
ok((await body.locator("h1").textContent())?.includes("Fidelity Fixture"), "Back restores the fixture");

console.log("path traversal and unlisted docs");
for (const bad of ["../../etc/passwd.md", "..%2F..%2Fetc%2Fpasswd.md", "/etc/passwd.md", "https://evil.example/x.md", "docs/CHECKPOINT.md", "<img src=x onerror=alert(1)>.md", "README.txt"]) {
  await page.goto(`${srv.url}?doc=${encodeURIComponent(bad)}`);
  await page.waitForFunction(() => document.getElementById("md-viewer")?.dataset.ready === "1");
  ok(await page.locator("#md-viewer").isHidden(), `?doc=${bad} rejected`);
}
const helpers = await page.evaluate(async () => {
  const m = await import("./assets/js/md-viewer.js");
  return {
    a: m.normalizeDocPath("./docs/perf.md"),
    b: m.normalizeDocPath("a/../b.md"),
    c: m.normalizeDocPath("javascript:alert(1).md"),
    d: m.normalizeDocPath("a\\b.md"),
    e: m.resolveRelative("specs/x/spec.md", "../../README.md"),
    f: m.resolveRelative("README.md", "../x.md"),
    g: m.servedPath("docs/perf.md", { pagesRoot: "docs/", mirror: "md/" }),
    h: m.servedPath("specs/a.md", { pagesRoot: "docs/", mirror: "md/" }),
  };
});
ok(helpers.a === "docs/perf.md" && helpers.b === null && helpers.c === null && helpers.d === null, "normalizeDocPath accepts/rejects");
ok(helpers.e === "README.md" && helpers.f === null, "resolveRelative stays inside the repo");
ok(helpers.g === "perf.md" && helpers.h === "md/specs/a.md", "servedPath: in place vs mirror");

console.log("every hub document renders");
for (const d of site.docs) {
  await page.goto(`${srv.url}?doc=${encodeURIComponent(d.path)}`);
  await page.waitForFunction((p) => document.querySelector("#md-title")?.textContent === p && !document.getElementById("md-viewer")?.hasAttribute("aria-busy"), d.path, { timeout: 30000 });
  const err = await body.locator(".md-error").count();
  const heads = await body.locator("h1, h2").count();
  ok(err === 0 && heads >= 1, `${d.path} (${heads} headings)`);
  const broken = await body.locator("img").evaluateAll((imgs) => (imgs.forEach((i) => (i.loading = "eager")), imgs)).then(() => body.locator("img").evaluateAll((imgs) =>
    Promise.all(imgs.map((i) => (i.complete ? i : new Promise((r) => (i.onload = i.onerror = () => r(i)))))).then((all) =>
      all.filter((i) => !i.src.startsWith("https://") && i.naturalWidth === 0).map((i) => i.getAttribute("src")),
    ),
  ));
  if (broken.length) ok(false, `${d.path}: broken images ${broken.join(", ")}`);
}

ok(dialogs === 0, "no dialogs opened");
ok(errors.length === 0, `no page errors${errors.length ? ": " + errors.join(" | ") : ""}`);
await browser.close();
await srv.close();
console.log(failures ? `viewer smoke: ${failures} FAILED` : "viewer smoke: PASS");
process.exit(failures ? 1 : 0);
