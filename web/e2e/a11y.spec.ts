// W-04: keyboard (cycle views, pause, zoom, fft, mesh) and an accessible name on every canvas.
import { expect, test } from "@playwright/test";
import { makeWav, waitFrames } from "./helpers";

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

// cap:views
test("w04_number_keys_cycle_hero_views", async ({ page }) => {
  const ids = ["neonMesh3d", "waterfall", "strip", "spectrum2d", "scope", "constellation", "tunnel"];
  const labels = ["3D Mesh", "Waterfall", "Strip", "Spectrum", "Scope", "Constellation", "Tunnel"];
  for (let i = 0; i < 7; i++) {
    await page.keyboard.press(String(i + 1));
    await expect.poll(() => page.evaluate(() => window.__hertzscape!.heroView())).toBe(ids[i]);
    await expect(page.locator("section.hero").getByRole("tab", { name: labels[i], exact: true })).toHaveAttribute("aria-selected", "true");
  }
});

// cap:transport
test("w04_space_pauses_and_resumes", async ({ page }) => {
  await page.keyboard.press(" ");
  await expect.poll(() => page.evaluate(() => window.__hertzscape!.paused())).toBe(true);
  await expect(page.getByRole("button", { name: /Resume/ })).toHaveAttribute("aria-pressed", "true");
  await page.keyboard.press(" ");
  await expect.poll(() => page.evaluate(() => window.__hertzscape!.paused())).toBe(false);
});

// cap:configure
// cap:multi-mesh
// cap:views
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

// cap:export
test("w04_snapshot_key_produces_png", async ({ page }) => {
  const dl = page.waitForEvent("download");
  await page.keyboard.press("s");
  const d = await dl;
  expect(d.suggestedFilename()).toMatch(/^hertzscape-.*\.png$/);
  await expect.poll(() => page.evaluate(() => window.__hertzscape!.lastSnapshot)).toMatch(/^data:image\/png/);
});

// Web open: the `o` key (and the File… button) open the file picker; the chosen file becomes the source.
// (Counts picker activations instead of awaiting Playwright's filechooser event, which never fires once an
// earlier test in the worker has triggered a download.)
// cap:open-source
test("x01_o_key_opens_file_picker_and_loads_file", async ({ page }) => {
  const input = page.getByTestId("file-input");
  await input.evaluate((el) => {
    const w = window as unknown as { __picks: number };
    w.__picks = 0;
    el.addEventListener("click", () => w.__picks++);
  });
  const picks = () => page.evaluate(() => (window as unknown as { __picks: number }).__picks);
  await page.keyboard.press("o");
  await expect.poll(picks).toBe(1);
  await page.getByRole("button", { name: "File…" }).click();
  await expect.poll(picks).toBe(2);
  await input.setInputFiles({ name: "picked.wav", mimeType: "audio/wav", buffer: makeWav(1) });
  await expect(page.getByRole("status")).toContainText("picked.wav", { timeout: 30_000 });
});

// Web configure panel: FFT size / window / averaging selects reconfigure the analyzer (bin count follows the FFT size).
// cap:configure
test("x01_panel_configures_fft_window_averaging", async ({ page }) => {
  // Live (non-deterministic) demo: the deterministic burst freezes after load, so reconfiguring would show nothing.
  await page.goto("/");
  await waitFrames(page, 5);
  const fft = page.getByRole("combobox", { name: "FFT size" });
  await fft.selectOption("1024");
  await expect.poll(() => page.evaluate(() => window.__hertzscape!.bins())).toBe(513);
  await fft.selectOption("8192");
  await expect.poll(() => page.evaluate(() => window.__hertzscape!.bins())).toBe(4097);
  const win = page.getByRole("combobox", { name: "Window function" });
  await win.selectOption("blackman");
  await expect(win).toHaveValue("blackman");
  const avg = page.getByRole("combobox", { name: "Averaging" });
  const other = await avg.locator("option").evaluateAll((os, cur) => os.map((o) => (o as HTMLOptionElement).value).find((v) => v !== cur), await avg.inputValue());
  await avg.selectOption(other!);
  await expect(avg).toHaveValue(other!);
  const f0 = await page.evaluate(() => window.__hertzscape!.frames());
  await waitFrames(page, f0 + 5);
});

// Web UI (mouse): hero view tabs switch views, the Mesh button adds bound meshes, Pause toggles transport, ⎙ PNG exports.
// cap:views
// cap:multi-mesh
// cap:transport
// cap:export
test("x01_toolbar_and_tabs_drive_views_meshes_pause_snapshot", async ({ page }) => {
  const hero = page.locator("section.hero");
  await hero.getByRole("tab", { name: "Waterfall", exact: true }).click();
  await expect.poll(() => page.evaluate(() => window.__hertzscape!.heroView())).toBe("waterfall");
  await hero.getByRole("tab", { name: "Constellation", exact: true }).click();
  await expect.poll(() => page.evaluate(() => window.__hertzscape!.heroView())).toBe("constellation");
  await page.getByRole("button", { name: /Mesh 1\/4/ }).click();
  await expect(page.getByRole("button", { name: /Mesh 2\/4/ })).toBeVisible();
  await expect.poll(() => page.evaluate(() => window.__hertzscape!.heroView())).toBe("neonMesh3d");
  await page.getByRole("button", { name: /Pause/ }).click();
  await expect.poll(() => page.evaluate(() => window.__hertzscape!.paused())).toBe(true);
  await page.getByRole("button", { name: /Resume/ }).click();
  await expect.poll(() => page.evaluate(() => window.__hertzscape!.paused())).toBe(false);
  const dl = page.waitForEvent("download");
  await page.getByRole("button", { name: /PNG/ }).click();
  expect((await dl).suggestedFilename()).toMatch(/^hertzscape-.*\.png$/);
});
