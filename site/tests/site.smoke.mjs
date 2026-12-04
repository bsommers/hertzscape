// Headless smoke test of the Pages landing page (docs/index.html), served under /hertzscape/ like
// GitHub Pages: loads without console errors, counters match site.json, explorer search and
// filters work, the gallery lightbox opens, copy buttons work, the docs hub opens documents, the
// layout holds on a phone, and the live demo link resolves and renders the WASM demo.
//   cd site && node tests/site.smoke.mjs
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright";
import { startServer } from "./serve.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const docsDir = join(here, "..", "..", "docs");
const site = JSON.parse(readFileSync(join(docsDir, "assets", "data", "site.json"), "utf8"));
const srv = await startServer({ root: docsDir });

let failures = 0;
const ok = (cond, msg) => {
  if (cond) console.log(`  ok   ${msg}`);
  else {
    failures++;
    console.log(`  FAIL ${msg}`);
  }
};

// SwiftShader so WebGL works headless for the demo check.
const browser = await chromium.launch({ args: ["--use-gl=angle", "--use-angle=swiftshader", "--enable-unsafe-swiftshader"] });
const ctx = await browser.newContext({ viewport: { width: 1366, height: 900 }, permissions: ["clipboard-read", "clipboard-write"] });
const page = await ctx.newPage();
const errors = [];
const watch = (p, tag) => {
  p.on("pageerror", (e) => errors.push(`${tag} pageerror: ${e.message}`));
  p.on("console", (m) => m.type() === "error" && errors.push(`${tag} console: ${m.text()}`));
  p.on("response", (r) => r.status() >= 400 && errors.push(`${tag} http ${r.status()} ${r.url()}`));
};
watch(page, "index");

console.log("landing page");
await page.goto(srv.url);
await page.waitForFunction(() => document.documentElement.dataset.siteReady);
ok((await page.evaluate(() => document.documentElement.dataset.siteReady)) === "1", "site.json loaded");
ok((await page.title()).includes("Hertzscape"), "title");
ok((await page.locator('meta[property="og:image"]').getAttribute("content")) === "https://bsommers.github.io/hertzscape/assets/logo.png", "og:image is the absolute Pages URL");
ok(await page.locator(".hero-logo").evaluate((i) => i.complete && i.naturalWidth > 0), "logo renders");
ok((await page.locator('[data-bind="version"]').first().textContent()) === site.version, `version ${site.version}`);
for (const [k, v] of Object.entries(site.counts)) {
  const el = page.locator(`[data-count="${k}"]`);
  if (await el.count()) ok((await el.textContent()) === String(v), `counter ${k} = ${v}`);
}

console.log("copy buttons");
const copies = await page.locator("button.copy").count();
ok(copies >= 9, `${copies} copy buttons`);
await page.locator('button[data-copy-target="qs-hero"]').click();
const clip = await page.evaluate(() => navigator.clipboard.readText());
ok(clip.startsWith("git clone https://github.com/bsommers/hertzscape") && clip.includes("cargo run -p hertzscape"), "hero quick start copies");
ok((await page.locator('button[data-copy-target="qs-hero"]').textContent()) === "Copied", "copy feedback");

console.log("explorer");
const total = site.capabilities.length + site.cli.length + site.keyboard.length + site.views.length + site.sources.length;
const cards = page.locator("#ex-results .ex-card");
ok((await cards.count()) === total, `all ${total} entries shown`);
await page.fill("#ex-search", "zoom");
const zoomN = await cards.count();
const zoomTexts = await cards.allTextContents();
ok(zoomN > 0 && zoomN < total && zoomTexts.every((t) => /zoom/i.test(t)), `search "zoom" → ${zoomN} matching entries`);
ok((await page.locator("#ex-results mark").count()) > 0, "matches highlighted");
ok((await page.locator("#ex-matrix tbody tr").count()) < site.capabilities.length, "matrix rows follow the search");
await page.fill("#ex-search", "");
await page.click('#ex-kinds [data-kind="cli"]');
ok((await cards.count()) === site.cli.length && (await page.locator('#ex-results .ex-card[data-kind="cli"]').count()) === site.cli.length, "CLI pill shows only CLI commands");
await page.click('#ex-kinds [data-kind="source"]');
ok((await cards.count()) === site.sources.length, "Sources pill");
await page.click('#ex-kinds [data-kind="key"]');
ok((await cards.count()) === site.keyboard.length, "Keyboard pill");
await page.click('#ex-kinds [data-kind="view"]');
ok((await cards.count()) === site.views.length, "Views pill");
await page.click('#ex-kinds [data-kind="capability"]');
await page.click('#ex-surfaces [data-surface="GPUI"]');
const gpui = site.capabilities.filter((c) => c.surfaces.GPUI).length;
ok((await cards.count()) === gpui, `surface GPUI → ${gpui} capabilities`);
ok((await page.locator("#ex-results .chip.hit").count()) === gpui, "surface chip highlighted");
await page.fill("#ex-search", "zzzznotathing");
ok((await cards.count()) === 0 && (await page.locator(".ex-empty").count()) === 1, "no-match message");
await page.fill("#ex-search", "");
await page.click('#ex-surfaces [data-surface="all"]');
await page.click('#ex-kinds [data-kind="all"]');
ok((await cards.count()) === total, "filters reset");

console.log("gallery");
const shots = await page.locator(".zoom").count();
ok(shots === 5, `${shots} gallery items`);
await page.locator(".zoom").first().click();
const dlg = page.locator("#lightbox");
ok(await dlg.evaluate((d) => d.open), "lightbox opens");
await page.waitForFunction(() => {
  const i = document.getElementById("lb-img");
  return i.complete && i.naturalWidth > 0;
});
ok(true, "full-size image loads");
ok(((await page.locator("#lb-caption").textContent()) ?? "").length > 20, "caption shown");
await page.click("#lb-next");
ok((await page.locator("#lb-count").textContent()) === `2 / ${shots}`, "next image");
await page.keyboard.press("ArrowLeft");
ok((await page.locator("#lb-count").textContent()) === `1 / ${shots}`, "arrow key navigation");
await page.click("#lb-zoom");
ok(await page.locator("#lb-stage").evaluate((s) => s.classList.contains("zoomed")), "zoom toggles");
for (let i = 0; i < shots; i++) {
  await page.click("#lb-next");
  await page.waitForFunction(() => {
    const im = document.getElementById("lb-img");
    return im.complete;
  });
  if (!(await page.locator("#lb-img").evaluate((im) => im.naturalWidth > 0))) ok(false, `lightbox image ${i + 1} failed`);
}
await page.keyboard.press("Escape");
ok(!(await dlg.evaluate((d) => d.open)), "Escape closes");

console.log("docs hub");
const docCards = await page.locator("#doc-cards .doc-card").count();
ok(docCards === site.docs.length, `${docCards} doc cards`);
await page.locator('#doc-cards button[data-md="docs/perf.md"]').click();
await page.waitForFunction(() => document.querySelector("#md-title")?.textContent === "docs/perf.md" && document.querySelector("#md-body h1"));
ok(page.url().includes("?doc=docs%2Fperf.md"), "doc card opens the viewer with a deep link");
ok((await page.locator("#md-body table").count()) >= 1, "perf tables render");
await page.click("#md-close");
ok(await page.locator("#md-viewer").isHidden(), "viewer closes");

console.log("demo link");
const demoHref = await page.locator("#demo-link").getAttribute("href");
ok(demoHref === "demo/?demo=1", `demo link ${demoHref}`);
const demo = await ctx.newPage();
watch(demo, "demo");
const resp = await demo.goto(new URL(demoHref, srv.url).href);
ok(resp?.status() === 200, "demo page resolves (200)");
await demo.waitForSelector("canvas", { timeout: 30000 });
await demo.waitForTimeout(2500);
ok((await demo.locator("canvas").count()) >= 1, `demo renders (${await demo.locator("canvas").count()} canvases)`);
ok((await demo.locator("body").innerText()).includes("Demo"), "demo source active");
await demo.close();

console.log("responsive + reduced motion");
const phone = await browser.newPage({ viewport: { width: 390, height: 844 }, reducedMotion: "reduce" });
watch(phone, "phone");
await phone.goto(srv.url);
await phone.waitForFunction(() => document.documentElement.dataset.siteReady === "1");
const overflow = await phone.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
ok(overflow <= 0, `no horizontal overflow on a phone (${overflow}px)`);
ok((await phone.evaluate(() => getComputedStyle(document.documentElement).scrollBehavior)) === "auto", "reduced motion disables smooth scroll");
await phone.close();

ok(errors.length === 0, `no console errors or failed requests${errors.length ? ": " + errors.join(" | ") : ""}`);
await browser.close();
await srv.close();
console.log(failures ? `site smoke: ${failures} FAILED` : "site smoke: PASS");
process.exit(failures ? 1 : 0);
