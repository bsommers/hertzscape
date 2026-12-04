import { darkTheme, lightTheme } from "lumagrid";
import { sampleData } from "lumagrid/testing";
import { describe, expect, it } from "vitest";
import { bindingsFor, candidateSlots, nextSlot } from "../src/app/meshes";
import { readParams } from "../src/app/params";
import { analyzerConfig, DEFAULT_SETTINGS, stepFftSize } from "../src/data/config";
import { DemoAudio, DemoIq } from "../src/data/demo";
import { parseCsv, parseCu8, wavSampleRate } from "../src/data/parse";
import { resolveServerUrl } from "../src/data/sources";
import { GridlineStore } from "../src/data/store";
import { programPairs } from "../src/gl/shaders";
import { StructBuffer } from "../src/gl/struct";
import { liveData, neonDataAdapter, neonThemeAdapter } from "../src/plugins/common";
import { squareRect, constellationPoints } from "../src/plugins/constellation";
import { findTrigger } from "../src/plugins/scope";
import { peakHoldStep } from "../src/plugins/spectrum2d";
import { bandHeatmapData, noteName, peakTableData } from "../src/plugins/widgets";
import { wallModel } from "../src/plugins/tunnel";
import type { SpectrumFrame } from "../src/proto/decode";
import { tronTheme } from "../src/theme/tron";
import { paletteCss, paletteV, PALETTE_ORDER } from "../src/theme/palette";

function frame(kind: SpectrumFrame["kind"], data: number[], extra: Partial<SpectrumFrame> = {}): SpectrumFrame {
  return {
    seq: 1n,
    t_ns: 0n,
    stream_id: 0,
    kind,
    kind_u8: 1,
    f_start_hz: 0,
    f_step_hz: 100,
    data: Float32Array.from(data),
    complex_source: false,
    fftshifted: false,
    band_edges_hz: null,
    overload: false,
    peak_hz_f64: null,
    ...extra,
  };
}

describe("plugin data adapters", () => {
  it("live data carries the store handle", () => {
    const store = new GridlineStore();
    const d = neonDataAdapter(liveData(store), { streamId: 1, palette: "synthwave" });
    expect(d.store).toBe(store);
    expect(d.streamId).toBe(1);
    expect(d.palette).toBe("synthwave");
    expect(d.source).toBe("live stream");
  });

  it("plain rows become normalized static levels (no store)", () => {
    const d = neonDataAdapter(sampleData);
    expect(d.store).toBeNull();
    expect(d.levels).toHaveLength(5);
    expect(Math.max(...d.levels)).toBe(1);
    expect(neonDataAdapter({ rows: [], fields: [] }).levels).toEqual([]);
  });

  it("theme adapter reacts to the theme", () => {
    expect(neonThemeAdapter(lightTheme)).not.toEqual(neonThemeAdapter(darkTheme));
    expect(neonThemeAdapter(tronTheme).accent).toBe("#18e0ff");
  });

  it("peak table rows sorted by level with note names", () => {
    const t = peakTableData(
      [
        { hz: 1000, db: -30 },
        { hz: 440, db: -10 },
      ],
      true,
    );
    expect(t.rows.map((r) => r.frequency)).toEqual(["440 Hz", "1.00 kHz"]);
    expect(t.rows[0]!.note).toBe("A4+0¢");
    expect(noteName(5)).toBe("—");
  });

  it("band heatmap samples the bands ring newest first", () => {
    const store = new GridlineStore();
    for (let i = 0; i < 70; i++) store.ingest(frame("bands_db", [i, -i], { band_edges_hz: Float64Array.of(100, 200, 400) }));
    const s = store.stream(0)!;
    const d = bandHeatmapData(s.bandsRing, s.bandCenters, 1 / 60, 3, 30);
    expect(d.rows).toHaveLength(6);
    expect(d.rows[0]).toEqual({ band: "141", time: "now", db: 69 });
    expect(d.rows[2]!.time).toBe("-0.5s");
    expect(d.rows[2]!.db).toBe(39);
  });
});

describe("store ingest", () => {
  it("power frames feed the default display channel from the first frame", () => {
    const store = new GridlineStore();
    store.registerStream({ id: 0, label: "t", sampleRate: 48000, centerHz: 0, complex: false });
    const bins = Array.from({ length: 2049 }, () => -100);
    bins[85] = -6; // ~1 kHz
    for (let i = 0; i < 3; i++) store.ingest(frame("power_db", bins, { f_step_hz: 48000 / 4096 }));
    const s = store.stream(0)!;
    const ch = s.channel();
    expect(ch.ring.written).toBe(3);
    expect(Math.max(...ch.ring.latest())).toBeCloseTo(-6);
    expect(s.range.dbMax).toBeGreaterThan(-6);
  });

  it("infers fs for streams seen only through frames", () => {
    const store = new GridlineStore();
    store.ingest(frame("power_db", new Array(513).fill(-80), { f_step_hz: 48000 / 1024 }));
    expect(store.stream(0)!.info.sampleRate).toBeCloseTo(48000);
  });

  it("peaks, time samples and IQ", () => {
    const store = new GridlineStore();
    store.ingest(frame("peaks", [1000, -3, 2000, -9]));
    store.ingest(frame("time_samples", [0, 1, 0, -1]));
    store.ingest(frame("iq_points", [0.1, 0.2]), 1);
    expect(store.stream(0)!.peaks).toEqual([
      { hz: 1000, db: -3 },
      { hz: 2000, db: -9 },
    ]);
    expect(Array.from(store.stream(0)!.time)).toEqual([0, 1, 0, -1]);
    expect(store.stream(1)!.iq.length).toBe(2);
  });
});

describe("view math", () => {
  it("peak hold decays then follows new maxima", () => {
    const hold = Float32Array.of(Number.NaN, -10);
    peakHoldStep(hold, Float32Array.of(-20, -30), 1);
    expect(Array.from(hold)).toEqual([-20, -11]);
    peakHoldStep(hold, Float32Array.of(-5, Number.NaN), 1);
    expect(Array.from(hold)).toEqual([-5, -12]);
  });

  it("scope trigger finds the first rising zero crossing", () => {
    expect(findTrigger([0.5, -0.2, -0.1, 0.3, 0.4, 0.1, 0, 0])).toBe(3);
    expect(findTrigger([1, 1, 1, 1])).toBe(0);
  });

  it("constellation rect is square and points map to data space", () => {
    const [x0, y0, x1, y1] = squareRect(400, 200, 0);
    expect((x1 - x0) * 400).toBeCloseTo((y1 - y0) * 200);
    const out = new Float32Array(8);
    expect(constellationPoints(Float32Array.of(0.5, -0.5, 0, 0), new Float32Array(0), 0.5, out, 2)).toBe(2);
    expect(Array.from(out.subarray(0, 2))).toEqual([0.75, 0.25]);
  });

  it("tunnel walls are rotations of one another", () => {
    const a = wallModel(0).elements;
    const b = wallModel(4).elements; // opposite wall: rotated by π
    expect(b[0]).toBeCloseTo(-a[0]!);
    expect(b[13]).toBeCloseTo(-a[13]!);
  });

  // cap:multi-mesh
  it("mesh slots: other streams first, then bands of stream 0, max 4", () => {
    const cands = candidateSlots([
      { id: 1, sampleRate: 250000, complex: true },
      { id: 0, sampleRate: 48000, complex: false },
    ]);
    expect(cands[0]).toEqual({ streamId: 0 });
    expect(cands[1]).toEqual({ streamId: 1 });
    expect(cands[2]).toEqual({ streamId: 0, band: [20, 500] });
    let cur = [{ streamId: 0 }];
    for (let i = 0; i < 5; i++) {
      const n = nextSlot(cur, cands);
      if (n) cur = [...cur, n];
    }
    expect(cur).toHaveLength(4);
    expect(new Set(bindingsFor(cur, "tron-ice").slice(0, 3).map((b) => b.palette)).size).toBe(3);
  });
});

describe("GPU-side layouts and generated assets", () => {
  it("Globals is 128 bytes with u32 members written as integers", () => {
    const g = new StructBuffer("Globals");
    expect(g.size).toBe(128);
    g.set("uv_flip", -1);
    expect(g.f32[120 / 4]).toBe(-1);
    const m = new StructBuffer("MeshParams");
    m.setU32("head", 7);
    expect(m.u32[80 / 4]).toBe(7);
    expect(() => m.set("head", 1)).toThrow();
    const v = m.version;
    m.setU32("head", 7);
    expect(m.version).toBe(v); // unchanged value → no re-upload
  });

  it("program pairs cover every module", () => {
    const pairs = programPairs().map((p) => `${p.module}:${p.vs.entry}+${p.fs.entry}`);
    expect(pairs).toContain("bloom:vs_fullscreen+fs_composite");
    expect(pairs).toContain("points:vs_point+fs_point");
    expect(pairs).toContain("points:vs_fade+fs_fade");
    expect(pairs).not.toContain("points:vs_fade+fs_point");
    expect(pairs).toHaveLength(11);
  });

  it("palettes decode from the generated JSON", () => {
    expect(PALETTE_ORDER).toContain("tron-ice");
    expect(paletteV(PALETTE_ORDER[0]!)).toBeCloseTo(0.5 / PALETTE_ORDER.length);
    expect(paletteCss("tron-ice", 1)).toMatch(/^#[0-9a-f]{6}$/);
  });
});

describe("sources, parsing and config", () => {
  it("demo generators are deterministic", () => {
    const a = new Float32Array(512);
    const b = new Float32Array(512);
    new DemoAudio(48000, 1).fill(a);
    new DemoAudio(48000, 1).fill(b);
    expect(a).toEqual(b);
    const iq = new Float32Array(64);
    new DemoIq().fill(iq);
    expect(iq.some((v) => v !== 0)).toBe(true);
  });

  it("parses WAV rate, cu8 and CSV (bounded, line-numbered errors)", () => {
    const wav = new ArrayBuffer(44);
    const dv = new DataView(wav);
    [..."RIFF"].forEach((c, i) => dv.setUint8(i, c.charCodeAt(0)));
    [..."WAVEfmt "].forEach((c, i) => dv.setUint8(8 + i, c.charCodeAt(0)));
    dv.setUint32(16, 16, true);
    dv.setUint32(24, 44100, true);
    expect(wavSampleRate(wav)).toBe(44100);
    expect(wavSampleRate(new ArrayBuffer(4))).toBeNull();
    expect(Array.from(parseCu8(Uint8Array.of(0, 255, 7).buffer))).toEqual([-1, 1]);
    expect(Array.from(parseCsv("# rate=8000\nt,v\n0,1\n1,2\n").samples)).toEqual([0, 1]);
    expect(parseCsv("# rate=8000\nt,v\n0,1\n").rate).toBe(8000);
    expect(parseCsv("a,b\n0,1\n", "b").column).toBe("b");
    expect(() => parseCsv("v\n1\nx\n")).toThrow(/line 3/);
  });

  // cap:configure
  it("analyzer config follows the viewer settings", () => {
    const c = analyzerConfig(DEFAULT_SETTINGS, true);
    expect(c.emit_iq).toBe(true);
    expect(c.bands).toEqual({ kind: "linear", count: 16 });
    expect(analyzerConfig({ ...DEFAULT_SETTINGS, averaging: "none" }, false).averaging).toEqual({ mode: "none" });
    expect(stepFftSize(4096, 1)).toBe(8192);
    expect(stepFftSize(256, -1)).toBe(256);
    expect(stepFftSize(65536, 1)).toBe(65536);
  });

  it("server URL and URL params", () => {
    const loc = { protocol: "http:", host: "localhost:5173" };
    expect(resolveServerUrl(null, loc)).toBe("ws://localhost:5173/ws");
    expect(resolveServerUrl("127.0.0.1:7878", loc)).toBe("ws://127.0.0.1:7878/ws");
    expect(resolveServerUrl("https://h.example", loc)).toBe("wss://h.example/ws");
    expect(resolveServerUrl("ws://a:1/x", loc)).toBe("ws://a:1/x");
    const p = readParams("?deterministic=1&frames=99999&server=x");
    expect(p).toMatchObject({ deterministic: true, frames: 3600, server: "x" });
    expect(p.demo).toBe(false);
    expect(readParams("?demo=1").demo).toBe(true);
  });
});

describe("peak label placement", async () => {
  const { placeLabels } = await import("../src/plugins/spectrum2d");
  it("stacks overlapping labels and leaves distant ones alone", () => {
    const out = placeLabels([
      { x: 100, y: 50 },
      { x: 120, y: 52 },
      { x: 400, y: 50 },
    ]);
    expect(out[0]).toEqual({ x: 100, y: 50 });
    expect(out[1]!.y).toBeLessThanOrEqual(50 - 16);
    expect(out[2]).toEqual({ x: 400, y: 50 });
  });
});
