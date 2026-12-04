import { describe, expect, it } from "vitest";
import { HistoryRing, MAX_HISTORY_ROWS } from "../src/data/ring";
import { rangeByteSpan, rowUploadRanges } from "../src/data/uploadMath";

describe("HistoryRing", () => {
  it("push advances head and keeps newest at age 0", () => {
    const r = new HistoryRing(3, 4);
    expect(r.head).toBe(-1);
    r.push([1, 1, 1]);
    r.push([2, 2, 2]);
    expect(r.head).toBe(1);
    expect(r.written).toBe(2);
    expect(r.at(0, 0)).toBe(2);
    expect(r.at(0, 1)).toBe(1);
    expect(Number.isNaN(r.at(0, 2))).toBe(true);
  });

  it("wraps around and matches the shader ring math", () => {
    const r = new HistoryRing(1, 3);
    for (let i = 1; i <= 5; i++) r.push([i]);
    expect(r.head).toBe(1);
    expect([0, 1, 2].map((a) => r.at(0, a))).toEqual([5, 4, 3]);
    expect(r.rowIndex(0)).toBe(1);
    expect(r.rowIndex(2)).toBe(2);
    // ages beyond the ring clamp to the oldest row (shader clamp)
    expect(r.at(0, 99)).toBe(3);
  });

  it("pads short rows with NaN and truncates long rows", () => {
    const r = new HistoryRing(3, 2);
    r.push([7]);
    expect(Array.from(r.latest()).map(Number.isNaN)).toEqual([false, true, true]);
    r.push([1, 2, 3, 4, 5]);
    expect(Array.from(r.latest())).toEqual([1, 2, 3]);
  });

  it("caps history at 4096 rows and rejects bad sizes", () => {
    expect(() => new HistoryRing(4, MAX_HISTORY_ROWS + 1)).toThrow(RangeError);
    expect(() => new HistoryRing(0, 4)).toThrow(RangeError);
    expect(() => new HistoryRing(4, 1.5)).toThrow(RangeError);
    expect(new HistoryRing(4, MAX_HISTORY_ROWS).rows).toBe(4096);
  });

  it("beginRow/commit writes in place without allocating", () => {
    const r = new HistoryRing(2, 2);
    const row = r.beginRow();
    row[0] = 9;
    row[1] = 8;
    r.commit();
    expect(row.buffer).toBe(r.data.buffer);
    expect(Array.from(r.latest())).toEqual([9, 8]);
  });
});

describe("texture row upload math", () => {
  it("nothing new → no upload", () => {
    expect(rowUploadRanges(5, 5, 4, 8)).toEqual([]);
    expect(rowUploadRanges(0, 0, -1, 8)).toEqual([]);
  });

  it("contiguous rows", () => {
    // rows 2,3,4 written (head 4)
    expect(rowUploadRanges(2, 5, 4, 8)).toEqual([{ start: 2, count: 3 }]);
    expect(rowUploadRanges(0, 1, 0, 8)).toEqual([{ start: 0, count: 1 }]);
  });

  it("wrapped rows split into two ranges", () => {
    // 4 new rows ending at head 1 in an 8-row ring: rows 6,7,0,1
    expect(rowUploadRanges(10, 14, 1, 8)).toEqual([
      { start: 6, count: 2 },
      { start: 0, count: 2 },
    ]);
  });

  it("more rows than the ring (or a reset) → one full upload", () => {
    expect(rowUploadRanges(0, 9, 0, 8)).toEqual([{ start: 0, count: 8 }]);
    expect(rowUploadRanges(0, 8, 7, 8)).toEqual([{ start: 0, count: 8 }]);
    expect(rowUploadRanges(20, 3, 2, 8)).toEqual([{ start: 0, count: 8 }]);
  });

  it("ranges cover exactly the written rows (property over many cases)", () => {
    for (let rows = 1; rows <= 9; rows++) {
      for (let prev = 0; prev < 20; prev++) {
        for (let fresh = 1; fresh < rows; fresh++) {
          const written = prev + fresh;
          const head = (written - 1) % rows;
          const got = new Set<number>();
          for (const g of rowUploadRanges(prev, written, head, rows)) for (let i = 0; i < g.count; i++) got.add(g.start + i);
          const want = new Set<number>();
          for (let k = prev; k < written; k++) want.add(k % rows);
          expect(got).toEqual(want);
        }
      }
    }
  });

  it("byte span of a range", () => {
    expect(rangeByteSpan({ start: 3, count: 2 }, 1024)).toEqual({ offset: 3 * 4096, length: 2 * 4096 });
  });
});
