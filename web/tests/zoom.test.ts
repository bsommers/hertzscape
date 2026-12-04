// T14 zoom FFT on the web surface: the Zoom input's text → AnalyzerConfig.zoom sent by `configure`
// (server) and passed to the wasm analyzer (standalone).
import { describe, expect, it } from "vitest";
import { analyzerConfig, DEFAULT_SETTINGS, parseHz, parseZoom } from "../src/data/config";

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
