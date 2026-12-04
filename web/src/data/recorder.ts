// Client-side recording (cap:record): analyzed GLF1 frames as a `.glfs` stream, the same layout the
// GPUI app writes (apps/gpui/src/export.rs `Recorder`): repeated `u32 LE length + GLF1 frame bytes`.
import { HEADER_LEN, MAGIC, MAX_WS_MESSAGE } from "../proto/decode";

/** Stop recording on its own past this size (keeps the page's memory bounded). */
export const MAX_RECORDING_BYTES = 256 * 1024 * 1024;

export class GlfsRecorder {
  private chunks: Uint8Array[] = [];
  bytes = 0;
  frames = 0;
  /** Set once the size cap was hit; further frames are dropped. */
  full = false;

  constructor(readonly maxBytes = MAX_RECORDING_BYTES) {}

  /**
   * Append one GLF1 frame. `streamId` (when given) overwrites the header's stream id, so lanes that
   * each run their own analyzer (stream 0 inside the WASM) keep distinct ids in the file.
   */
  push(frame: Uint8Array, streamId?: number): boolean {
    if (this.full) return false;
    if (frame.byteLength < HEADER_LEN || frame.byteLength > MAX_WS_MESSAGE || !MAGIC.every((b, i) => frame[i] === b)) return false;
    const need = 4 + frame.byteLength;
    if (this.bytes + need > this.maxBytes) {
      this.full = true;
      return false;
    }
    const rec = new Uint8Array(need);
    const dv = new DataView(rec.buffer);
    dv.setUint32(0, frame.byteLength, true);
    rec.set(frame, 4);
    if (streamId !== undefined) dv.setUint16(4 + 8, streamId & 0xffff, true);
    this.chunks.push(rec);
    this.bytes += need;
    this.frames++;
    return true;
  }

  /** The whole recording as one buffer. */
  finish(): Uint8Array {
    const out = new Uint8Array(this.bytes);
    let o = 0;
    for (const c of this.chunks) {
      out.set(c, o);
      o += c.byteLength;
    }
    this.chunks = [];
    return out;
  }
}

export function recordingName(now = new Date()): string {
  return `hertzscape-${now.toISOString().replace(/[:.]/g, "-").slice(0, 19)}.glfs`;
}

/** Browser download of a finished recording; returns the file name. */
export function downloadRecording(bytes: Uint8Array, name = recordingName()): string {
  const url = URL.createObjectURL(new Blob([bytes as BlobPart], { type: "application/octet-stream" }));
  const a = document.createElement("a");
  a.href = url;
  a.download = name;
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 10_000);
  return name;
}
