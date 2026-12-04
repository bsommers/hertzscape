import { describe, expect, it } from "vitest";
import { applyColumnMap, axisToHz, buildColumnMap, formatHz, formatHzShort, freqTicks, hzToAxis, maxHoldDecimate } from "../src/data/resample";

describe("display resampling", () => {
  it("max-hold keeps a narrow carrier when decimating", () => {
    const src = new Float32Array(1000).fill(-100);
    src[503] = -10;
    const out = new Float32Array(10);
    maxHoldDecimate(src, out);
    expect(out[5]).toBe(-10);
    expect(Array.from(out).filter((v) => v === -10)).toHaveLength(1);
  });

  it("linear column map over the full span max-holds bins", () => {
    const bins = 1025;
    const src = new Float32Array(bins).fill(-90);
    src[512] = -3;
    const map = buildColumnMap(0, 24000 / 1024, bins, 64, { scale: "linear", fMin: 0, fMax: 24000 });
    const dst = new Float32Array(64);
    applyColumnMap(map, src, dst);
    expect(Math.max(...dst)).toBe(-3);
    expect(dst[Math.round(0.5 * 63)]).toBe(-3);
  });

  it("log axis round-trips Hz and interpolates narrow columns", () => {
    const axis = { scale: "log" as const, fMin: 20, fMax: 20000 };
    expect(axisToHz(0, axis)).toBeCloseTo(20);
    expect(axisToHz(1, axis)).toBeCloseTo(20000);
    expect(hzToAxis(632.455, axis)).toBeCloseTo(0.5, 3);
    const bins = 129;
    const src = Float32Array.from({ length: bins }, (_, i) => i);
    const map = buildColumnMap(0, 24000 / 128, bins, 256, axis);
    const dst = new Float32Array(256);
    applyColumnMap(map, src, dst);
    for (let j = 1; j < 256; j++) expect(dst[j]!).toBeGreaterThanOrEqual(dst[j - 1]! - 1e-6);
    expect(map.b1[0]! < map.b0[0]!).toBe(true); // lowest columns are narrower than a bin
  });

  it("ticks and labels", () => {
    expect(freqTicks({ scale: "log", fMin: 20, fMax: 24000 })).toContain(1000);
    expect(freqTicks({ scale: "linear", fMin: 0, fMax: 1000 }, 5)).toEqual([0, 200, 400, 600, 800, 1000]);
    expect(formatHz(1000)).toBe("1.00 kHz");
    expect(formatHz(433.92e6)).toBe("433.920 MHz");
    expect(formatHzShort(10000)).toBe("10k");
    expect(formatHzShort(50)).toBe("50");
  });
});
