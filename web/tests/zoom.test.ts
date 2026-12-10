// T14 zoom FFT on the web surface: the Zoom input's text → AnalyzerConfig.zoom sent by `configure`
// (server) and passed to the wasm analyzer (standalone).
import { describe, expect, it } from "vitest";
import { analyzerConfig, DEFAULT_SETTINGS, parseHz, parseZoom, steppedZoom } from "../src/data/config";
import { keyToAction } from "../src/app/keymap";

describe("zoom setting", () => {
  it("parses CENTER:SPAN with k/M suffixes like sa_core::Zoom::parse", () => {
    expect(parseHz("1.5k")).toBe(1500);
    expect(parseHz("100.1M")).toBeCloseTo(100.1e6, 6);
    expect(parseHz("10 Hz")).toBe(10);
    expect(parseHz("1x")).toBeNull();
    expect(parseZoom("")).toBeNull();
    expect(parseZoom("10k:1k")).toEqual({ center_hz: 10_000, span_hz: 1_000 });
    expect(parseZoom("100.1M:200k")).toEqual({ center_hz: 100.1e6, span_hz: 200e3 });
    for (const bad of ["10k", "a:1", "1k:0", "1k:-5", "1k:1k:1", ":"]) expect(parseZoom(bad), bad).toBeUndefined();
  });

  // cap:zoom
  it("analyzerConfig carries the zoom (null when off or invalid)", () => {
    expect(analyzerConfig(DEFAULT_SETTINGS, false).zoom).toBeNull();
    expect(analyzerConfig({ ...DEFAULT_SETTINGS, zoom: "10k:1k" }, false).zoom).toEqual({ center_hz: 10_000, span_hz: 1_000 });
    expect(analyzerConfig({ ...DEFAULT_SETTINGS, zoom: "junk" }, true).zoom).toBeNull();
  });
});

// Mirrors sa_core's zoom_stepped_keyboard_policy (same inputs, same answers).
describe("zoom keys z / Z", () => {
  const audio = { sampleRate: 48_000, centerHz: 0, complex: false };

  // cap:zoom
  it("maps z in, Z out, and not while typing", () => {
    expect(keyToAction({ key: "z" })).toEqual({ type: "bandZoom", in: true });
    expect(keyToAction({ key: "Z" })).toEqual({ type: "bandZoom", in: false });
    expect(keyToAction({ key: "z", targetTag: "INPUT" })).toBeNull();
  });

  // cap:zoom
  it("steps the band like sa_core::Zoom::stepped", () => {
    const z1 = steppedZoom("", audio, 1000, true);
    expect(parseZoom(z1)).toEqual({ center_hz: 1000, span_hz: 6000 });
    const z2 = steppedZoom(z1, audio, 5, true);
    expect(parseZoom(z2)).toEqual({ center_hz: 1000, span_hz: 3000 });
    expect(steppedZoom(z2, audio, null, false)).toBe(z1);
    expect(steppedZoom("1000:24000", audio, null, false)).toBe("");
    expect(steppedZoom("", audio, null, false)).toBe("");
    expect(parseZoom(steppedZoom("", audio, 99_000, true))?.center_hz).toBe(24_000);
    expect(parseZoom(steppedZoom("", { sampleRate: 2.4e6, centerHz: 100e6, complex: true }, null, true))?.center_hz).toBe(100e6);
    const tiny = `1000:${48_000 / 2 ** 24}`;
    expect(steppedZoom(tiny, audio, null, true)).toBe(tiny);
    expect(steppedZoom(z1, { ...audio, sampleRate: 0 }, null, true)).toBe(z1);
  });
});
