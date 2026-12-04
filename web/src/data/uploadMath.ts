// Which texture rows to re-upload after a ring advanced. The GPU copy of a HistoryRing is updated
// with texSubImage2D on just the changed rows; this computes those rows as at most two contiguous
// ranges (the second one appears when the writes wrapped around the end of the ring).

export interface RowRange {
  /** First texture row. */
  start: number;
  /** Number of rows. */
  count: number;
}

/**
 * Rows to upload when the ring went from `prevWritten` to `written` total rows pushed, with the
 * newest row now at `head`. Returns [] when nothing changed and one full range when more rows
 * than the ring holds were written (everything changed) or the ring was reset.
 */
export function rowUploadRanges(prevWritten: number, written: number, head: number, rows: number): RowRange[] {
  if (rows <= 0 || written <= 0 || head < 0) return [];
  if (written === prevWritten) return [];
  const fresh = written - prevWritten;
  if (fresh < 0 || fresh >= rows) return [{ start: 0, count: rows }];
  const end = head + 1; // exclusive
  const start = end - fresh;
  if (start >= 0) return [{ start, count: fresh }];
  // Wrapped: [rows + start, rows) then [0, end).
  return [
    { start: rows + start, count: -start },
    { start: 0, count: end },
  ];
}

/** Byte offset and length in the ring's Float32Array for a range (for tests and raw GL paths). */
export function rangeByteSpan(range: RowRange, width: number): { offset: number; length: number } {
  return { offset: range.start * width * 4, length: range.count * width * 4 };
}
