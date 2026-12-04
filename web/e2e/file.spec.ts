// W-01: standalone viewer, drop a WAV → mesh + waterfall render; screenshot compare (±3 %).
import { expect, test } from "@playwright/test";
import { canvasLuma, dropFile, isGlError, makeWav, waitFrames } from "./helpers";

// cap:open-source
test("w01_drop_wav_renders_mesh_and_waterfall", async ({ page }) => {
  const errors: string[] = [];
  page.on("console", (m) => m.type() === "error" && errors.push(m.text()));
  page.on("pageerror", (e) => errors.push(e.message));
  await page.goto("/?deterministic=1&frames=240");
  await waitFrames(page, 10); // demo running first
  await dropFile(page, "tones.wav", makeWav());
  await expect(page.getByRole("status")).toContainText("tones.wav", { timeout: 30_000 });
  await waitFrames(page, 100);
  // Let every canvas render the frozen history a few times.
  await page.waitForTimeout(2500);

  const hero = page.locator("section.hero");
  const wf = page.locator('section[aria-label="Waterfall"]');
  await expect(hero.locator('canvas[aria-label^="Neon 3D mesh"]')).toBeVisible();
  await expect(wf.locator("canvas")).toBeVisible();
  // Visible = clearly brighter than the empty void.
  expect(await canvasLuma(page, "section.hero")).toBeGreaterThan(12);
  expect(await canvasLuma(page, 'section[aria-label="Waterfall"]')).toBeGreaterThan(8);

  await expect(hero).toHaveScreenshot("w01-mesh.png", { maxDiffPixelRatio: 0.03 });
  await expect(wf).toHaveScreenshot("w01-waterfall.png", { maxDiffPixelRatio: 0.03 });
  expect(errors.filter(isGlError)).toEqual([]);
});
