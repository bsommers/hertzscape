// Data adapters for the lumagrid native widgets: peak table (DataTable) and band-power heatmap.
import type { TransformedData } from "lumagrid";
import { formatHz, formatHzShort } from "../data/resample";
import type { HistoryRing } from "../data/ring";
import type { Peak } from "../data/store";

const NOTES = ["C", "C♯", "D", "D♯", "E", "F", "F♯", "G", "G♯", "A", "A♯", "B"];

/** Nearest equal-tempered note (A4 = 440 Hz) with cents, for audio-range frequencies. */
export function noteName(hz: number): string {
  if (!(hz >= 16 && hz <= 20_000)) return "—";
  const m = 69 + 12 * Math.log2(hz / 440);
  const r = Math.round(m);
  const cents = Math.round((m - r) * 100);
  return `${NOTES[((r % 12) + 12) % 12]}${Math.floor(r / 12) - 1}${cents >= 0 ? "+" : ""}${cents}¢`;
}

export function peakTableData(peaks: Peak[], audio: boolean, max = 8): TransformedData {
  const rows = peaks
    .filter((p) => Number.isFinite(p.hz) && Number.isFinite(p.db))
    .slice()
    .sort((a, b) => b.db - a.db)
    .slice(0, max)
    .map((p, i) => ({ "#": i + 1, frequency: formatHz(p.hz), level_db: Number(p.db.toFixed(1)), note: audio ? noteName(p.hz) : "—" }));
  return {
    rows,
    fields: [
      { key: "#", type: "number", label: "#" },
      { key: "frequency", type: "string", label: "Frequency" },
      { key: "level_db", type: "number", label: "dB" },
      { key: "note", type: "string", label: "Note" },
    ],
  };
}

/**
 * Band-power heatmap rows sampled from the bands history ring: `slots` snapshots `stride` rows apart
 * (newest first), one cell per (band, snapshot) with a relative time label.
 */
export function bandHeatmapData(ring: HistoryRing | null, centers: number[], rowPeriod: number, slots = 8, stride = 30): TransformedData {
  const rows: TransformedData["rows"] = [];
  if (ring && ring.written > 0) {
    const n = Math.min(slots, Math.ceil(ring.written / stride));
    for (let k = 0; k < n; k++) {
      const age = k * stride;
      const label = k === 0 ? "now" : `-${(age * rowPeriod).toFixed(1)}s`;
      for (let b = 0; b < ring.width; b++) {
        const db = ring.at(b, age);
        rows.push({ band: formatHzShort(centers[b] ?? b), time: label, db: Number.isFinite(db) ? Number(db.toFixed(1)) : -160 });
      }
    }
  }
  return {
    rows,
    fields: [
      { key: "band", type: "string", label: "Band" },
      { key: "time", type: "string", label: "Time" },
      { key: "db", type: "number", label: "dB" },
    ],
  };
}
