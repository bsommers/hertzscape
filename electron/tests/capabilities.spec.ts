// X-01: the Electron column of contracts/surfaces.md, exercised in the real app (web/dist viewer
// inside the Electron window + sidecar). Native dialogs are stubbed in the main process so the File
// menu flows run unattended. Each test carries `// cap:<id>` tags for scripts/check_surfaces.py.
import { expect, test, type ElectronApplication, type Page } from "@playwright/test";
import { existsSync } from "node:fs";
import { readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import { launch, ROOT, type Launched } from "./helpers";

const WEB_DIST = path.join(ROOT, "..", "web", "dist");
const PNG_SIG = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];

/** 16-bit mono PCM WAV with a pure tone. */
function wav(freq: number, seconds = 1, fs = 48_000): Buffer {
  const n = Math.round(seconds * fs);
  const b = Buffer.alloc(44 + n * 2);
  b.write("RIFF", 0);
  b.writeUInt32LE(36 + n * 2, 4);
  b.write("WAVEfmt ", 8);
  b.writeUInt32LE(16, 16);
  b.writeUInt16LE(1, 20);
  b.writeUInt16LE(1, 22);
  b.writeUInt32LE(fs, 24);
  b.writeUInt32LE(fs * 2, 28);
  b.writeUInt16LE(2, 32);
  b.writeUInt16LE(16, 34);
  b.write("data", 36);
  b.writeUInt32LE(n * 2, 40);
  for (let i = 0; i < n; i++) b.writeInt16LE(Math.round(0.5 * 32767 * Math.sin((2 * Math.PI * freq * i) / fs)), 44 + i * 2);
  return b;
}

/** Clicks a native application-menu item by label (what a user's menu click runs). */
async function clickMenu(app: ElectronApplication, label: string): Promise<void> {
  const found = await app.evaluate(({ Menu }, want) => {
    const walk = (m: Electron.Menu | null | undefined): Electron.MenuItem | undefined => {
      for (const it of m?.items ?? []) {
        if (it.label === want) return it;
        const sub = walk(it.submenu);
        if (sub) return sub;
      }
      return undefined;
    };
    const item = walk(Menu.getApplicationMenu());
    if (!item) return false;
    (item.click as unknown as () => void)();
    return true;
  }, label);
  expect(found, `menu item "${label}"`).toBe(true);
}

async function hz<T>(page: Page, fn: string): Promise<T> {
  return page.evaluate((f) => (window as any).__hertzscape[f](), fn);
}

let L: Launched;
let app: ElectronApplication;
let page: Page;

test.beforeAll(async () => {
  test.skip(!existsSync(path.join(WEB_DIST, "index.html")), "web/dist not built (cd web && npm run build)");
  L = await launch({ HERTZSCAPE_WEB_DIR: WEB_DIST });
  app = L.app;
  page = L.page;
  // (waitForFunction needs eval, which the app CSP forbids; poll over CDP instead.)
  await expect
    .poll(() => page.evaluate(() => typeof (window as any).__hertzscape?.frames), { timeout: 30_000 })
    .toBe("function");
});
test.afterAll(async () => {
  await app?.close();
});

// Runs first (before any test switches to the demo). Electron loads the viewer with ?server=<sidecar ws>;
// the viewer must still take the token from the preload bridge, or the sidecar answers `unauthorized` (1008).
// cap:open-source
test("electron_viewer_attaches_to_sidecar_with_bridge_token", async () => {
  await expect.poll(() => hz<string>(page, "sourceKind"), { timeout: 20_000 }).toBe("server");
  await expect.poll(() => hz<string>(page, "sourceState"), { timeout: 20_000 }).toBe("running");
  await page.waitForTimeout(1000); // an auth failure would flip this to "error" after hello
  expect(await hz<string>(page, "sourceState")).toBe("running");
});

// Still attached to the sidecar (these run before any test switches to the demo): the picker lists the
// sidecar's sources over the control channel (`list_sources`) and opens the pick.
// cap:list-sources
test("x01_electron_sources_dialog_lists_sidecar_sources", async () => {
  expect(await hz<string>(page, "sourceKind")).toBe("server");
  await page.getByRole("button", { name: "Sources" }).click();
  await expect(page.getByRole("heading", { name: "Server sources" })).toBeVisible();
  const list = page.getByRole("list", { name: "Available sources" });
  await expect(list.locator("button[data-source]").first()).toBeVisible({ timeout: 10_000 });
  const keys = await list.locator("button[data-source]").evaluateAll((els) => els.map((e) => e.getAttribute("data-source")!));
  const gen = keys.find((k) => k.startsWith("srv:gen:"));
  expect(gen, `a generator preset in ${keys.join(", ")}`).toBeTruthy();
  await list.locator(`button[data-source="${gen}"]`).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect.poll(() => hz<number>(page, "frames"), { timeout: 20_000 }).toBeGreaterThan(5);
  expect(await hz<string>(page, "sourceState")).not.toBe("error");
});

// GET /api/pipeline.d2 from the sidecar (bearer token from the bridge, allowed by the app CSP), drawn as SVG.
// cap:pipeline-d2
test("x01_electron_pipeline_dialog_renders_sidecar_d2", async () => {
  const csp: string[] = [];
  page.on("console", (m) => /Content Security Policy/i.test(m.text()) && csp.push(m.text()));
  await page.getByRole("button", { name: "Pipeline" }).click();
  const svg = page.getByRole("img", { name: "Processing pipeline diagram" });
  await expect(svg.locator('g.pl-node[data-class="source"]').first()).toBeVisible({ timeout: 10_000 });
  await expect(svg.locator('g.pl-node[data-class="analyzer"]').first()).toBeVisible();
  await expect(svg.locator('g.pl-node[data-class="client"]').first()).toBeVisible();
  await page.getByText("D2 source").click();
  await expect(page.getByTestId("pipeline-d2")).toContainText("GENERATED by hertzscape");
  await page.getByRole("button", { name: "Close" }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  expect(csp, "no CSP violations").toEqual([]);
});

/** Restarts the viewer's in-app demo source (WASM DSP inside the Electron renderer). */
async function demo(): Promise<void> {
  await page.getByRole("button", { name: "Demo" }).click();
  await expect.poll(() => hz<number>(page, "frames"), { timeout: 20_000 }).toBeGreaterThan(5);
}

// cap:open-source
test("x01_electron_menu_open_file_opens_on_sidecar", async ({}, info) => {
  const file = info.outputPath("tone.wav");
  await writeFile(file, wav(1000));
  await app.evaluate(({ dialog }, p) => {
    const g = globalThis as any;
    g.__x01Errors = [];
    dialog.showOpenDialog = (async () => ({ canceled: false, filePaths: [p] })) as any;
    dialog.showErrorBox = ((t: string, c: string) => g.__x01Errors.push(`${t}: ${c}`)) as any;
  }, file);
  // The renderer is told about the opened file through the preload bridge.
  await page.evaluate(() => {
    const w = window as any;
    w.__x01Opened = null;
    w.hertzscape.onMenu((a: string, p: unknown) => {
      if (a === "file-opened") w.__x01Opened = p;
    });
  });
  await clickMenu(app, "Open…");
  await expect.poll(() => page.evaluate(() => (window as any).__x01Opened), { timeout: 20_000 }).not.toBeNull();
  const opened = await page.evaluate(() => (window as any).__x01Opened);
  expect(opened.path).toBe(file);
  expect(opened.name).toBe("tone.wav");
  expect(opened.streamIds.length).toBeGreaterThan(0);
  expect(await app.evaluate(() => (globalThis as any).__x01Errors)).toEqual([]);
});

// cap:open-source
test("x01_electron_drop_file_opens_in_viewer", async () => {
  const bytes = [...wav(2000)];
  await page.evaluate((arr) => {
    const f = new File([new Uint8Array(arr)], "dropped.wav", { type: "audio/wav" });
    const dt = new DataTransfer();
    dt.items.add(f);
    window.dispatchEvent(new DragEvent("dragover", { dataTransfer: dt, cancelable: true }));
    window.dispatchEvent(new DragEvent("drop", { dataTransfer: dt, cancelable: true }));
  }, bytes);
  await expect(page.getByRole("status")).toContainText("dropped.wav", { timeout: 20_000 });
  await expect.poll(() => hz<number>(page, "frames"), { timeout: 20_000 }).toBeGreaterThan(5);
});

// cap:configure
test("x01_electron_panel_configures_fft_window_avg", async () => {
  await demo();
  await page.getByLabel("FFT size").selectOption("1024");
  await expect(page.locator('[aria-label="Spectrum"] .panel-hint')).toContainText("513 bins", { timeout: 10_000 });
  await page.getByLabel("FFT size").selectOption("4096");
  await expect(page.locator('[aria-label="Spectrum"] .panel-hint')).toContainText("2049 bins", { timeout: 10_000 });
  await page.getByLabel("Window function").selectOption("blackman");
  await expect(page.getByLabel("Window function")).toHaveValue("blackman");
  await page.getByLabel("Averaging").selectOption("peak_hold");
  await expect(page.getByLabel("Averaging")).toHaveValue("peak_hold");
  await expect(page.getByRole("status")).not.toContainText("error");
});

// cap:views
test("x01_electron_view_menu_switches_hero_view", async () => {
  await demo();
  const first = await hz<string>(page, "heroView");
  // Each label selects the view it names (menu order must match the viewer's VIEW_ORDER).
  for (const [item, id] of [["2  Waterfall", "waterfall"], ["4  Spectrum", "spectrum2d"], ["6  Constellation", "constellation"], ["7  Tunnel", "tunnel"]]) {
    await clickMenu(app, item);
    await expect.poll(() => hz<string>(page, "heroView"), { message: item }).toBe(id);
  }
  await clickMenu(app, "1  Mesh 3D");
  await expect.poll(() => hz<string>(page, "heroView")).toBe(first);
});

// cap:multi-mesh
test("x01_electron_add_mesh_menu_binds_second_stream", async () => {
  await demo(); // two streams: demo audio + demo IQ
  expect(await hz<number>(page, "streams")).toBe(2);
  const btn = page.getByRole("button", { name: /Mesh/ });
  await expect(btn).toContainText("1/4");
  await clickMenu(app, "Add Mesh");
  await expect(btn).toContainText("2/4");
  // `x` removes it again (same action map as the menu).
  await page.locator("body").press("x");
  await expect(btn).toContainText("1/4");
});

// cap:transport
test("x01_electron_pause_resume_seek", async () => {
  await demo();
  await page.getByRole("button", { name: /Pause/ }).click();
  await expect.poll(() => hz<boolean>(page, "paused")).toBe(true);
  await expect(page.getByRole("status")).toHaveClass(/st-paused/);
  const f0 = await hz<number>(page, "frames");
  await page.waitForTimeout(500);
  expect(await hz<number>(page, "frames"), "no frames while paused").toBe(f0);
  // Seek keys reach the source without breaking it (demo is live, so the position is unchanged).
  await page.locator("body").press("ArrowRight");
  await page.locator("body").press("ArrowLeft");
  await page.getByRole("button", { name: /Resume/ }).click();
  await expect.poll(() => hz<boolean>(page, "paused")).toBe(false);
  await expect.poll(() => hz<number>(page, "frames")).toBeGreaterThan(f0);
});

// cap:export
test("x01_electron_save_snapshot_writes_png", async ({}, info) => {
  await demo();
  const menuPng = info.outputPath("menu.png");
  const keyPng = info.outputPath("key.png");
  await app.evaluate(({ dialog }, paths) => {
    const queue = [...paths];
    dialog.showSaveDialog = (async () => ({ canceled: false, filePath: queue.shift() })) as any;
  }, [menuPng, keyPng]);
  // File > Save Snapshot (main-process capturePage).
  await clickMenu(app, "Save Snapshot");
  await expect.poll(() => existsSync(menuPng), { timeout: 15_000 }).toBe(true);
  // `s` in the viewer composites the canvases and hands the PNG to main over the bridge.
  await page.locator("body").press("s");
  await expect.poll(() => existsSync(keyPng), { timeout: 15_000 }).toBe(true);
  for (const p of [menuPng, keyPng]) {
    await expect.poll(async () => (await readFile(p)).byteLength, { timeout: 5_000 }).toBeGreaterThan(1000);
    const b = await readFile(p);
    expect([...b.subarray(0, 8)], `${path.basename(p)} is a PNG`).toEqual(PNG_SIG);
  }
});

// `r` and File > Start/Stop Recording: the analyzed frames go to a .glfs (u32 LE length + GLF1 frame
// records, the GPUI layout) saved through the validated `saveRecording` bridge.
// cap:record
test("x01_electron_record_key_and_menu_save_glfs", async ({}, info) => {
  await demo();
  const keyFile = info.outputPath("key.glfs");
  const menuFile = info.outputPath("menu.glfs");
  await app.evaluate(({ dialog }, paths) => {
    const queue = [...paths];
    dialog.showSaveDialog = (async () => ({ canceled: false, filePath: queue.shift() })) as any;
  }, [keyFile, menuFile]);
  await page.locator("body").press("r");
  await expect.poll(() => hz<string>(page, "recording")).toBe("client");
  await expect.poll(() => hz<number>(page, "recordFrames"), { timeout: 20_000 }).toBeGreaterThan(10);
  await page.locator("body").press("r");
  await expect.poll(() => existsSync(keyFile), { timeout: 15_000 }).toBe(true);
  await clickMenu(app, "Start/Stop Recording");
  await expect.poll(() => hz<string>(page, "recording")).toBe("client");
  await expect.poll(() => hz<number>(page, "recordFrames"), { timeout: 20_000 }).toBeGreaterThan(5);
  await clickMenu(app, "Start/Stop Recording");
  await expect.poll(() => existsSync(menuFile), { timeout: 15_000 }).toBe(true);
  for (const p of [keyFile, menuFile]) {
    const b = await readFile(p);
    let o = 0;
    let n = 0;
    while (o < b.length) {
      const len = b.readUInt32LE(o);
      expect(b.subarray(o + 4, o + 8).toString("latin1"), `${path.basename(p)} record ${n}`).toBe("GLF1");
      o += 4 + len;
      n++;
    }
    expect(o).toBe(b.length);
    expect(n).toBeGreaterThan(5);
  }
  expect(await hz<string>(page, "recording")).toBe("off");
});
