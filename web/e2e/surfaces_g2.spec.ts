// Web column of contracts/surfaces.md for list-sources, pipeline-d2 and record, standalone mode
// (the attached-server variants live in live.spec.ts, which runs a real `hertzscape serve`).
import { readFile } from "node:fs/promises";
import { expect, test, type Page } from "@playwright/test";
import { waitFrames } from "./helpers";

/** Checks a .glfs buffer: `u32 LE length + "GLF1"…` records back to back; returns the frame count. */
function glfsFrames(b: Buffer): number {
  let o = 0;
  let n = 0;
  while (o < b.length) {
    const len = b.readUInt32LE(o);
    expect(len).toBeGreaterThanOrEqual(48);
    expect(b.subarray(o + 4, o + 8).toString("latin1")).toBe("GLF1");
    o += 4 + len;
    n++;
  }
  expect(o).toBe(b.length);
  return n;
}

async function hz<T>(page: Page, f: string): Promise<T> {
  return page.evaluate((k) => (window.__hertzscape as unknown as Record<string, () => T>)[k]!(), f);
}

// cap:list-sources
test("g2_sources_dialog_lists_builtin_sources_and_opens_one", async ({ page }) => {
  await page.goto("/?deterministic=1&frames=60");
  await waitFrames(page, 5);
  await page.getByRole("button", { name: "Sources" }).click();
  const list = page.getByRole("list", { name: "Available sources" });
  await expect(list.getByRole("button")).toHaveCount(5);
  for (const t of ["Demo · chirp", "Demo audio", "Demo IQ", "Microphone", "File…"]) await expect(list.getByRole("button", { name: new RegExp(t) })).toBeVisible();
  await list.getByRole("button", { name: /Demo IQ/ }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect.poll(() => hz<number>(page, "streams")).toBe(1);
  await expect(page.getByRole("status")).toContainText("Demo IQ");
});

// cap:pipeline-d2
test("g2_pipeline_dialog_renders_local_pipeline_svg_and_d2", async ({ page, context }) => {
  await context.grantPermissions(["clipboard-read", "clipboard-write"]);
  await page.goto("/?deterministic=1&frames=60");
  await waitFrames(page, 5);
  await page.getByRole("button", { name: "Pipeline" }).click();
  const svg = page.getByRole("img", { name: "Processing pipeline diagram" });
  await expect(svg).toBeVisible();
  // demo = two lanes: 2 sources, 2 analyzers, 2 streams, 1 client (this viewer); src→an, an→st, st→client edges.
  await expect(svg.locator("g.pl-node")).toHaveCount(7);
  await expect(svg.locator("g.pl-edge")).toHaveCount(6);
  await expect(svg.locator('g.pl-node[data-id="cl_0"]')).toContainText("web · this viewer");
  await page.getByText("D2 source").click();
  await expect(page.getByTestId("pipeline-d2")).toContainText("direction: right");
  await page.getByRole("button", { name: "Copy D2" }).click();
  await expect(page.getByRole("button", { name: "Copied" })).toBeVisible();
  expect(await page.evaluate(() => navigator.clipboard.readText())).toContain("an_1 -> st_1");
  const dl = page.waitForEvent("download");
  await page.getByRole("button", { name: "Save SVG" }).click();
  const d = await dl;
  expect(d.suggestedFilename()).toBe("hertzscape-pipeline.svg");
  expect(await readFile((await d.path())!, "utf8")).toMatch(/^<svg[^>]*xmlns="http:\/\/www.w3.org\/2000\/svg"/);
  await page.keyboard.press("Escape");
  await expect(page.getByRole("dialog")).toHaveCount(0);
});

// cap:record
test("g2_r_key_and_button_record_glfs_download", async ({ page }) => {
  await page.goto("/"); // live demo (no server behind vite preview): frames keep flowing
  await waitFrames(page, 5);
  await page.locator("body").press("r");
  await expect.poll(() => hz<string>(page, "recording")).toBe("client");
  await expect(page.getByRole("button", { name: /Stop/ })).toHaveAttribute("aria-pressed", "true");
  await expect.poll(() => hz<number>(page, "recordFrames"), { timeout: 20_000 }).toBeGreaterThan(20);
  const dl = page.waitForEvent("download");
  await page.locator("body").press("r");
  const d = await dl;
  expect(d.suggestedFilename()).toMatch(/^hertzscape-.*\.glfs$/);
  const n = glfsFrames(await readFile((await d.path())!));
  expect(n).toBeGreaterThan(20);
  const last = await hz<{ mode: string; frames: number; bytes: number }>(page, "lastRecording");
  expect(last.mode).toBe("client");
  expect(last.frames).toBe(n);
  // The Record button does the same.
  await page.getByRole("button", { name: /Rec/ }).click();
  await expect.poll(() => hz<string>(page, "recording")).toBe("client");
  await expect.poll(() => hz<number>(page, "recordFrames"), { timeout: 20_000 }).toBeGreaterThan(5);
  const dl2 = page.waitForEvent("download");
  await page.getByRole("button", { name: /Stop/ }).click();
  expect(glfsFrames(await readFile((await (await dl2).path())!))).toBeGreaterThan(5);
  await expect.poll(() => hz<string>(page, "recording")).toBe("off");
});

// cap:zoom
test("g2_z_keys_step_the_zoom_band", async ({ page }) => {
  await page.goto("/?demo=1");
  await page.waitForFunction(() => (window.__hertzscape?.frames() ?? 0) > 5);
  const input = page.getByLabel("Zoom center:span");
  await page.keyboard.press("z");
  await expect(input).toHaveValue(/^[\d.]+:6000$/);
  await page.keyboard.press("z");
  await expect(input).toHaveValue(/^[\d.]+:3000$/);
  await page.keyboard.press("Shift+Z");
  await page.keyboard.press("Shift+Z");
  await page.keyboard.press("Shift+Z");
  await page.keyboard.press("Shift+Z");
  await expect(input).toHaveValue("");
  const before = await page.evaluate(() => window.__hertzscape!.frames());
  await page.waitForFunction((n) => window.__hertzscape!.frames() > n + 5, before);
});
