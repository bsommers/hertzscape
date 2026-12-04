// W-02: the web viewer attached to a live `hertzscape serve --source gen:…` hub.
// Asserts: live GLF1 frames arrive over the WebSocket, `seq` strictly increases per (stream, kind),
// and the page renders at ≥ 50 fps (requestAnimationFrame rate; every GL canvas uses frameloop="always",
// so each rAF tick is a rendered frame). Frame *delivery* rate is measured and reported alongside.
import { spawn, spawnSync, type ChildProcess } from "node:child_process";
import { existsSync } from "node:fs";
import { mkdtemp, readdir, readFile, rm, stat } from "node:fs/promises";
import { createServer } from "node:net";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { expect, test } from "@playwright/test";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const TARGET = process.env.CARGO_TARGET_DIR ?? "/datanapps/cargo-target/spectrum-analyzer";
const BIN = process.env.HERTZSCAPE_BIN ?? resolve(TARGET, "debug/hertzscape");
const PAGE_ORIGIN = "http://127.0.0.1:4173"; // playwright.config.ts webServer
const MIN_FPS = Number(process.env.W02_MIN_FPS ?? "50");
const SAMPLE_MS = 5_000;

let server: ChildProcess | null = null;
let port = 0;
let serverLog = "";

function freePort(): Promise<number> {
  return new Promise((ok, fail) => {
    const s = createServer();
    s.once("error", fail);
    s.listen(0, "127.0.0.1", () => {
      const p = (s.address() as { port: number }).port;
      s.close(() => ok(p));
    });
  });
}

async function waitHealthy(url: string, ms: number): Promise<void> {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    if (server?.exitCode != null) throw new Error(`hertzscape exited ${server.exitCode}:\n${serverLog}`);
    try {
      if ((await fetch(url)).ok) return;
    } catch {
      /* not up yet */
    }
    await new Promise((r) => setTimeout(r, 100));
  }
  throw new Error(`hertzscape not healthy at ${url}:\n${serverLog}`);
}

test.describe.configure({ mode: "serial" });
// fps is a property of the host GPU, so this file asks Chromium for the hardware GPU (ANGLE/Vulkan)
// instead of the suite-wide SwiftShader. W02_SOFTWARE=1 keeps SwiftShader. When the page still ends up
// on a software rasterizer (no usable GPU), render fps is reported but not asserted; the ≥ 50 check then
// applies to frame *delivery* (frames ingested by the viewer per second) — see the annotation.
if (process.env.W02_SOFTWARE !== "1") {
  test.use({ launchOptions: { args: ["--use-angle=vulkan", "--enable-gpu", "--ignore-gpu-blocklist", "--enable-features=Vulkan", "--disable-vulkan-surface"] } });
}

test.beforeAll(async () => {
  test.setTimeout(600_000);
  if (!existsSync(BIN)) {
    const b = spawnSync("cargo", ["build", "-p", "hertzscape"], { cwd: ROOT, stdio: "inherit", env: { ...process.env, CARGO_TARGET_DIR: TARGET } });
    if (b.status !== 0) throw new Error("cargo build -p hertzscape failed");
  }
  port = await freePort();
  // Loopback bind: no token required (S-03 only demands one off-loopback).
  server = spawn(BIN, ["serve", "--port", String(port), "--source", "gen:multitone?f=1000&fs=192000", "--cors", PAGE_ORIGIN], {
    cwd: ROOT,
    stdio: ["ignore", "pipe", "pipe"],
    env: Object.fromEntries(Object.entries(process.env).filter(([k]) => k !== "HERTZSCAPE_TOKEN")),
  });
  server.stdout!.on("data", (d) => (serverLog += d));
  server.stderr!.on("data", (d) => (serverLog += d));
  await waitHealthy(`http://127.0.0.1:${port}/healthz`, 30_000);
});

test.afterAll(async () => {
  if (server && server.exitCode == null) {
    const done = new Promise((r) => server!.once("exit", r));
    server.kill("SIGTERM");
    const t = setTimeout(() => server?.kill("SIGKILL"), 5_000);
    await done;
    clearTimeout(t);
  }
  server = null;
});

test("w02_live_frames_seq_increasing_and_fps", async ({ page }) => {
  // Observe what the page receives: wrap WebSocket before the app loads and record the GLF1 header
  // (kind @6, stream_id @8, seq @12) of every binary message.
  await page.addInitScript(() => {
    const seen: { kind: number; stream: number; seq: number; t: number }[] = [];
    (window as unknown as { __w02: typeof seen }).__w02 = seen;
    const Orig = window.WebSocket;
    class Tap extends Orig {
      constructor(url: string | URL, protocols?: string | string[]) {
        super(url, protocols);
        this.addEventListener("message", (ev: MessageEvent) => {
          if (!(ev.data instanceof ArrayBuffer) || ev.data.byteLength < 48) return;
          const v = new DataView(ev.data);
          if (v.getUint32(0, false) !== 0x474c4631) return; // "GLF1"
          seen.push({ kind: v.getUint8(6), stream: v.getUint16(8, true), seq: Number(v.getBigUint64(12, true)), t: performance.now() });
        });
      }
    }
    window.WebSocket = Tap as typeof WebSocket;
  });
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));

  await page.goto(`/?server=ws://127.0.0.1:${port}/ws`);
  await page.waitForFunction(() => (window.__hertzscape?.frames() ?? 0) >= 30, undefined, { timeout: 60_000 });

  // Measure over a fixed window: rAF ticks (render fps), app-ingested frames and WS frames.
  const m = await page.evaluate(async (ms) => {
    const w = window as unknown as { __w02: { kind: number; stream: number; seq: number; t: number }[] };
    const f0 = window.__hertzscape!.frames();
    const n0 = w.__w02.length;
    let ticks = 0;
    const t0 = performance.now();
    await new Promise<void>((done) => {
      const loop = () => {
        ticks++;
        if (performance.now() - t0 < ms) requestAnimationFrame(loop);
        else done();
      };
      requestAnimationFrame(loop);
    });
    const dt = (performance.now() - t0) / 1000;
    const gl = document.createElement("canvas").getContext("webgl2");
    const ext = gl?.getExtension("WEBGL_debug_renderer_info");
    const renderer = gl ? String(gl.getParameter(ext ? ext.UNMASKED_RENDERER_WEBGL : gl.RENDERER)) : "none";
    return { renderer, renderFps: ticks / dt, ingestFps: (window.__hertzscape!.frames() - f0) / dt, wireMsgsPerS: (w.__w02.length - n0) / dt, seen: w.__w02 };
  }, SAMPLE_MS);

  // seq strictly increasing per (stream, kind).
  const last = new Map<string, number>();
  let violations = 0;
  for (const f of m.seen) {
    const k = `${f.stream}/${f.kind}`;
    const p = last.get(k);
    if (p !== undefined && f.seq <= p) violations++;
    last.set(k, f.seq);
  }
  const software = /swiftshader|llvmpipe|software/i.test(m.renderer);
  const report = `W-02 renderer="${m.renderer}"${software ? " (software: render fps not asserted)" : ""} renderFps=${m.renderFps.toFixed(1)} ingestFps=${m.ingestFps.toFixed(1)} wireMsgs/s=${m.wireMsgsPerS.toFixed(1)} frames=${m.seen.length} streams/kinds=${[...last.keys()].join(",")} seqViolations=${violations}`;
  console.log(report);
  test.info().annotations.push({ type: "W-02", description: report });

  expect(m.seen.length, "live frames over the WebSocket").toBeGreaterThan(100);
  expect(violations, "seq must strictly increase per stream/kind").toBe(0);
  expect(errors, "no page errors").toEqual([]);
  // Delivery: the hub emits at output_rate_hz (60); the viewer must ingest ≥ MIN_FPS of them.
  expect(m.ingestFps, `frames ingested by the viewer ≥ ${MIN_FPS}/s`).toBeGreaterThanOrEqual(MIN_FPS);
  if (!software) expect(m.renderFps, `render fps ≥ ${MIN_FPS}`).toBeGreaterThanOrEqual(MIN_FPS);
});

async function attached(page: import("@playwright/test").Page): Promise<void> {
  await page.goto(`/?server=ws://127.0.0.1:${port}/ws`);
  await page.waitForFunction(() => (window.__hertzscape?.frames() ?? 0) >= 10, undefined, { timeout: 60_000 });
}

// Attached mode: the picker asks the server over the control channel (`list_sources`) and `open`s the pick.
// cap:list-sources
test("g2_attached_sources_dialog_uses_list_sources", async ({ page }) => {
  const sent: string[] = [];
  page.on("websocket", (ws) => ws.on("framesent", (f) => typeof f.payload === "string" && sent.push(f.payload)));
  await attached(page);
  await page.getByRole("button", { name: "Sources" }).click();
  await expect(page.getByRole("heading", { name: "Server sources" })).toBeVisible();
  const list = page.getByRole("list", { name: "Available sources" });
  await expect(list.getByRole("button").first()).toBeVisible();
  expect(sent.some((s) => JSON.parse(s).op === "list_sources")).toBe(true);
  const ids = await list.locator("button[data-source]").evaluateAll((els) => els.map((e) => e.getAttribute("data-source")!.slice(4)));
  expect(ids.some((id) => id.startsWith("gen:multitone"))).toBe(true); // the open source
  const other = ids.find((id) => id.startsWith("gen:") && !id.startsWith("gen:multitone"));
  expect(other, `a generator preset besides the open one in ${ids.join(", ")}`).toBeTruthy();
  await list.locator(`button[data-source="srv:${other}"]`).click();
  await expect.poll(() => sent.some((s) => JSON.parse(s).op === "open" && JSON.parse(s).uri === other)).toBe(true);
  await expect.poll(() => page.evaluate(() => window.__hertzscape!.frames()), { timeout: 30_000 }).toBeGreaterThan(5);
});

// Attached mode: GET /api/pipeline.d2 from the server, drawn as SVG in the page.
// cap:pipeline-d2
test("g2_attached_pipeline_fetches_server_d2_and_renders_svg", async ({ page }) => {
  await attached(page);
  const resp = page.waitForResponse((r) => r.url().endsWith("/api/pipeline.d2"));
  await page.getByRole("button", { name: "Pipeline" }).click();
  expect((await resp).status()).toBe(200);
  const svg = page.getByRole("img", { name: "Processing pipeline diagram" });
  await expect(svg.locator('g.pl-node[data-class="source"]').first()).toContainText("gen:multitone");
  await expect(svg.locator('g.pl-node[data-class="client"]').first()).toContainText("web");
  await page.getByText("D2 source").click();
  await expect(page.getByTestId("pipeline-d2")).toContainText("GENERATED by hertzscape");
});

// Attached mode `r` on a server without --record-dir: the server refuses (`forbidden`), the viewer says
// "server recording disabled" and records the frames it receives as a local .glfs instead.
// cap:record
test("g2_attached_record_disabled_falls_back_to_local_glfs", async ({ page }) => {
  await attached(page);
  await page.locator("body").press("r");
  await expect.poll(() => page.evaluate(() => window.__hertzscape!.recording())).toBe("client");
  await expect(page.getByRole("status")).toContainText("server recording disabled");
  await expect.poll(() => page.evaluate(() => window.__hertzscape!.recordFrames()), { timeout: 20_000 }).toBeGreaterThan(10);
  const dl = page.waitForEvent("download");
  await page.locator("body").press("r");
  const b = await readFile((await (await dl).path())!);
  expect(b.subarray(4, 8).toString("latin1")).toBe("GLF1");
  const last = await page.evaluate(() => window.__hertzscape!.lastRecording());
  expect(last!.mode).toBe("client");
  expect(last!.frames).toBeGreaterThan(10);
});

// Attached mode `r` on `hertzscape serve --record-dir`: the control-channel `record` op records the raw
// input on the server; the reply names the file inside the record dir.
// cap:record
test("g2_attached_record_on_server_with_record_dir", async ({ page }) => {
  const dir = await mkdtemp(resolve(process.env.CLAUDE_CODE_TMPDIR ?? "/datanapps/claude-tmp", "hz-rec-"));
  const p2 = await freePort();
  const srv = spawn(BIN, ["serve", "--port", String(p2), "--source", "gen:sine?f=1000", "--record-dir", dir, "--cors", PAGE_ORIGIN], { cwd: ROOT, stdio: "ignore" });
  try {
    const end = Date.now() + 30_000;
    while (Date.now() < end && !(await fetch(`http://127.0.0.1:${p2}/healthz`).then((r) => r.ok, () => false))) await new Promise((r) => setTimeout(r, 100));
    const sent: string[] = [];
    page.on("websocket", (ws) => ws.on("framesent", (f) => typeof f.payload === "string" && sent.push(f.payload)));
    await page.goto(`/?server=ws://127.0.0.1:${p2}/ws`);
    await page.waitForFunction(() => (window.__hertzscape?.frames() ?? 0) >= 10, undefined, { timeout: 60_000 });
    await page.locator("body").press("r");
    await expect.poll(() => page.evaluate(() => window.__hertzscape!.recording())).toBe("server");
    expect(sent.map((s) => JSON.parse(s)).find((m) => m.op === "record")).toMatchObject({ op: "record", action: "start" });
    await expect(page.getByRole("status")).toContainText("server recording");
    await page.waitForTimeout(1000);
    await page.locator("body").press("r");
    await expect.poll(() => page.evaluate(() => window.__hertzscape!.recording())).toBe("off");
    await expect.poll(() => page.evaluate(() => window.__hertzscape!.lastRecording()?.name ?? null)).not.toBeNull();
    const last = (await page.evaluate(() => window.__hertzscape!.lastRecording()))!;
    expect(last.mode).toBe("server");
    expect(last.frames, "samples written").toBeGreaterThan(0);
    const files = await readdir(dir);
    expect(files).toContain(last.name);
    expect((await stat(resolve(dir, last.name!))).size).toBeGreaterThan(1000);
  } finally {
    srv.kill("SIGTERM");
    await rm(dir, { recursive: true, force: true });
  }
});
