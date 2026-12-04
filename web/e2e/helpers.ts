import type { Page } from "@playwright/test";

/** 16-bit PCM mono WAV: 1 kHz + 5 kHz tones and a 200 Hz → 8 kHz log chirp (deterministic). */
export function makeWav(seconds = 2, fs = 48000): Buffer {
  const n = Math.round(seconds * fs);
  const buf = Buffer.alloc(44 + n * 2);
  buf.write("RIFF", 0);
  buf.writeUInt32LE(36 + n * 2, 4);
  buf.write("WAVEfmt ", 8);
  buf.writeUInt32LE(16, 16);
  buf.writeUInt16LE(1, 20); // PCM
  buf.writeUInt16LE(1, 22); // mono
  buf.writeUInt32LE(fs, 24);
  buf.writeUInt32LE(fs * 2, 28);
  buf.writeUInt16LE(2, 32);
  buf.writeUInt16LE(16, 34);
  buf.write("data", 36);
  buf.writeUInt32LE(n * 2, 40);
  let phase = 0;
  for (let i = 0; i < n; i++) {
    const t = i / fs;
    const f = 200 * Math.pow(8000 / 200, t / seconds);
    phase += (2 * Math.PI * f) / fs;
    const s = 0.3 * Math.sin(2 * Math.PI * 1000 * t) + 0.1 * Math.sin(2 * Math.PI * 5000 * t) + 0.2 * Math.sin(phase);
    buf.writeInt16LE(Math.round(Math.max(-1, Math.min(1, s)) * 32767), 44 + i * 2);
  }
  return buf;
}

/** Drop a file onto the page through a real DataTransfer `drop` event. */
export async function dropFile(page: Page, name: string, bytes: Buffer, mime = "audio/wav"): Promise<void> {
  await page.evaluate(
    ({ name, b64, mime }) => {
      const bin = atob(b64);
      const u8 = new Uint8Array(bin.length);
      for (let i = 0; i < bin.length; i++) u8[i] = bin.charCodeAt(i);
      const dt = new DataTransfer();
      dt.items.add(new File([u8], name, { type: mime }));
      window.dispatchEvent(new DragEvent("dragover", { dataTransfer: dt, bubbles: true, cancelable: true }));
      window.dispatchEvent(new DragEvent("drop", { dataTransfer: dt, bubbles: true, cancelable: true }));
    },
    { name, b64: bytes.toString("base64"), mime },
  );
}

/** Mean luminance (0..255) of a canvas inside `selector` (canvases keep their drawing buffer). */
export async function canvasLuma(page: Page, selector: string): Promise<number> {
  return page.evaluate((sel) => {
    const c = document.querySelector(`${sel} canvas`) as HTMLCanvasElement | null;
    if (!c) return -1;
    const o = document.createElement("canvas");
    o.width = 160;
    o.height = 90;
    const g = o.getContext("2d")!;
    g.drawImage(c, 0, 0, o.width, o.height);
    const d = g.getImageData(0, 0, o.width, o.height).data;
    let s = 0;
    for (let i = 0; i < d.length; i += 4) s += 0.2126 * d[i]! + 0.7152 * d[i + 1]! + 0.0722 * d[i + 2]!;
    return s / (d.length / 4);
  }, selector);
}

export async function waitFrames(page: Page, min: number): Promise<void> {
  await page.waitForFunction((m) => (window.__hertzscape?.frames() ?? 0) >= m, min, { timeout: 60_000 });
}

/** Console messages that indicate GL / shader trouble. */
export function isGlError(text: string): boolean {
  return /shader|WebGLProgram|GL_INVALID|INVALID_OPERATION|INVALID_VALUE|link|compile/i.test(text) && !/deprecated/i.test(text);
}

declare global {
  interface Window {
    __hertzscape?: { frames: () => number; streams: () => number; lastSnapshot: string | null; heroView: () => string; zoom: () => number; paused: () => boolean; bins: () => number; sourceKind: () => string; sourceState: () => string; recording: () => "off" | "client" | "server"; recordFrames: () => number; lastRecording: () => { mode: "client" | "server"; name: string | null; bytes: number; frames: number } | null };
  }
}
