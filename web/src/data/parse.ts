// Bounded parsers for dropped / opened files (plan.md §5.3: cap untrusted lengths before allocating).

/** Largest file the viewer reads into memory. */
export const MAX_FILE_BYTES = 512 * 1024 * 1024;
/** Largest CSV text accepted (characters). */
export const MAX_CSV_CHARS = 64 * 1024 * 1024;

export type FileKind = "wav" | "audio" | "cf32" | "cu8" | "csv" | "unknown";

export function fileKind(name: string): FileKind {
  const n = name.toLowerCase();
  if (n.endsWith(".wav")) return "wav";
  if (/\.(flac|mp3|ogg|oga|m4a|aac|webm)$/.test(n)) return "audio";
  if (n.endsWith(".cf32") || n.endsWith(".fc32") || n.endsWith(".raw32")) return "cf32";
  if (n.endsWith(".cu8") || n.endsWith(".iq") || n.endsWith(".bin")) return "cu8";
  if (n.endsWith(".csv") || n.endsWith(".tsv") || n.endsWith(".txt")) return "csv";
  return "unknown";
}

/** Sample rate from a RIFF/WAVE `fmt ` chunk, or null. Walks at most 64 chunks. */
export function wavSampleRate(buf: ArrayBuffer): number | null {
  if (buf.byteLength < 12) return null;
  const dv = new DataView(buf);
  const tag = (o: number) => String.fromCharCode(dv.getUint8(o), dv.getUint8(o + 1), dv.getUint8(o + 2), dv.getUint8(o + 3));
  if (tag(0) !== "RIFF" || tag(8) !== "WAVE") return null;
  let off = 12;
  for (let i = 0; i < 64 && off + 8 <= buf.byteLength; i++) {
    const id = tag(off);
    const size = dv.getUint32(off + 4, true);
    if (id === "fmt " && off + 16 <= buf.byteLength && size >= 16) {
      const rate = dv.getUint32(off + 12, true);
      return rate >= 1000 && rate <= 768_000 ? rate : null;
    }
    off += 8 + size + (size & 1);
  }
  return null;
}

/** Interleaved IQ f32 from raw cf32 (little-endian). A partial trailing sample is dropped. */
export function parseCf32(buf: ArrayBuffer): Float32Array {
  const n = Math.floor(buf.byteLength / 8) * 2;
  const out = new Float32Array(n);
  const dv = new DataView(buf);
  for (let i = 0; i < n; i++) out[i] = dv.getFloat32(i * 4, true);
  return out;
}

/** Interleaved IQ f32 from raw cu8 (rtl-sdr style, offset binary, (v - 127.5) / 127.5). */
export function parseCu8(buf: ArrayBuffer): Float32Array {
  const b = new Uint8Array(buf);
  const n = b.length & ~1;
  const out = new Float32Array(n);
  for (let i = 0; i < n; i++) out[i] = (b[i]! - 127.5) / 127.5;
  return out;
}

export interface CsvResult {
  samples: Float32Array;
  column: string;
  /** Sample rate from a `rate=`/`fs=` comment or header hint, if any. */
  rate: number | null;
}

/**
 * First numeric column of a CSV/TSV (header optional). Non-numeric cells in that column are an
 * error naming the line (plan.md I-05 semantics).
 */
export function parseCsv(text: string, column?: string): CsvResult {
  if (text.length > MAX_CSV_CHARS) throw new Error(`CSV larger than ${MAX_CSV_CHARS} characters`);
  const lines = text.split(/\r?\n/);
  let rate: number | null = null;
  const body: { line: number; cells: string[] }[] = [];
  for (let i = 0; i < lines.length; i++) {
    const raw = lines[i]!.trim();
    if (raw === "") continue;
    if (raw.startsWith("#")) {
      const m = /(?:rate|fs|sample_rate)\s*[=:]\s*([0-9.eE+]+)/.exec(raw);
      if (m) rate = Number(m[1]);
      continue;
    }
    body.push({ line: i + 1, cells: raw.split(/[,\t;]/).map((c) => c.trim()) });
  }
  if (body.length === 0) throw new Error("CSV has no rows");
  const first = body[0]!;
  const hasHeader = first.cells.some((c) => c !== "" && Number.isNaN(Number(c)));
  const header = hasHeader ? first.cells : first.cells.map((_, i) => `col${i + 1}`);
  const rows = hasHeader ? body.slice(1) : body;
  let col = column !== undefined ? header.indexOf(column) : -1;
  if (col < 0) {
    col = header.findIndex((_, i) => rows.length > 0 && !Number.isNaN(Number(rows[0]!.cells[i])) && rows[0]!.cells[i] !== "");
  }
  if (col < 0) throw new Error("CSV has no numeric column");
  const out = new Float32Array(rows.length);
  for (let r = 0; r < rows.length; r++) {
    const cell = rows[r]!.cells[col];
    const v = Number(cell);
    if (cell === undefined || cell === "" || !Number.isFinite(v)) {
      throw new Error(`CSV line ${rows[r]!.line}: column "${header[col]}" is not numeric`);
    }
    out[r] = v;
  }
  return { samples: out, column: header[col]!, rate };
}

/** Normalize to peak 1 when the data is not already in [-1, 1] (CSV columns are arbitrary units). */
export function normalizePeak(x: Float32Array): Float32Array {
  let m = 0;
  for (let i = 0; i < x.length; i++) m = Math.max(m, Math.abs(x[i]!));
  if (m <= 1 || m === 0) return x;
  const out = new Float32Array(x.length);
  for (let i = 0; i < x.length; i++) out[i] = x[i]! / m;
  return out;
}
