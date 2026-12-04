// W-04: keyboard (cycle views, pause, zoom, fft, mesh) and an accessible name on every canvas.
import { expect, test } from "@playwright/test";
import { waitFrames } from "./helpers";

test.beforeEach(async ({ page }) => {
  await page.goto("/?deterministic=1&frames=60");
  await waitFrames(page, 5);
});

test("w04_every_canvas_has_an_accessible_name", async ({ page }) => {
  const canvases = page.locator("canvas");
  await expect(canvases).toHaveCount(6);
  // Names are set when each GL context is created; poll until all six report one.
  await expect
    .poll(() => canvases.evaluateAll((els) => els.filter((e) => e.getAttribute("role") === "img" && (e.getAttribute("aria-label")?.trim().length ?? 0) > 5).length))
    .toBe(6);
  for (const label of ["Hero view", "Waterfall", "Band strip", "Band power", "Spectrum", "Scope", "Constellation", "Peaks"]) {
    await expect(page.getByRole("region", { name: label })).toBeVisible();
  }
});

test("w04_number_keys_cycle_hero_views", async ({ page }) => {
  const ids = ["neonMesh3d", "waterfall", "strip", "spectrum2d", "scope", "constellation", "tunnel"];
  const labels = ["3D Mesh", "Waterfall", "Strip", "Spectrum", "Scope", "Constellation", "Tunnel"];
  for (let i = 0; i < 7; i++) {
    await page.keyboard.press(String(i + 1));
    await expect.poll(() => page.evaluate(() => window.__hertzscape!.heroView())).toBe(ids[i]);
    await expect(page.locator("section.hero").getByRole("tab", { name: labels[i], exact: true })).toHaveAttribute("aria-selected", "true");
  }
});

test("w04_space_pauses_and_resumes", async ({ page }) => {
  await page.keyboard.press(" ");
  await expect.poll(() => page.evaluate(() => window.__hertzscape!.paused())).toBe(true);
  await expect(page.getByRole("button", { name: /Resume/ })).toHaveAttribute("aria-pressed", "true");
  await page.keyboard.press(" ");
  await expect.poll(() => page.evaluate(() => window.__hertzscape!.paused())).toBe(false);
});

test("w04_zoom_fft_window_and_mesh_keys", async ({ page }) => {
  await page.keyboard.press("+");
  await expect.poll(() => page.evaluate(() => window.__hertzscape!.zoom())).toBeLessThan(1);
  await page.keyboard.press("-");
  await page.keyboard.press("-");
  await expect.poll(() => page.evaluate(() => window.__hertzscape!.zoom())).toBeGreaterThan(1);
  const fft = page.getByRole("combobox", { name: "FFT size" });
  await page.keyboard.press("]");
  await expect(fft).toHaveValue("8192");
  await page.keyboard.press("[");
  await page.keyboard.press("[");
  await expect(fft).toHaveValue("2048");
  await page.keyboard.press("w");
  await expect(page.getByRole("combobox", { name: "Window function" })).toHaveValue("hamming");
  await page.keyboard.press("m");
  await expect(page.getByRole("button", { name: /Mesh 2\/4/ })).toBeVisible();
  await page.keyboard.press("x");
  await expect(page.getByRole("button", { name: /Mesh 1\/4/ })).toBeVisible();
});

test("w04_controls_are_keyboard_reachable", async ({ page }) => {
  const seen = new Set<string>();
  for (let i = 0; i < 40; i++) {
    await page.keyboard.press("Tab");
    const d = await page.evaluate(() => {
      const a = document.activeElement as HTMLElement | null;
      return a ? `${a.tagName}:${a.getAttribute("aria-label") ?? a.textContent?.trim() ?? ""}` : "";
    });
    seen.add(d);
  }
  for (const want of ["BUTTON:Demo", "BUTTON:Mic", "INPUT:Server URL", "SELECT:FFT size", "SELECT:Window function", "SELECT:Averaging", "SELECT:Palette", "BUTTON:Keyboard help"]) {
    expect([...seen]).toContain(want);
  }
  expect([...seen].some((s) => s.startsWith("BUTTON:") && s.includes("3D Mesh"))).toBe(true);
});

test("w04_snapshot_key_produces_png", async ({ page }) => {
  const dl = page.waitForEvent("download");
  await page.keyboard.press("s");
  const d = await dl;
  expect(d.suggestedFilename()).toMatch(/^hertzscape-.*\.png$/);
  await expect.poll(() => page.evaluate(() => window.__hertzscape!.lastSnapshot)).toMatch(/^data:image\/png/);
});
