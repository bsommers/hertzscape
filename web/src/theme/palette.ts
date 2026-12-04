// Palettes from the generated palettes.json (256 RGBA8 sRGB entries per palette).
import palettes from "../gen/palettes.json";

interface PaletteFile {
  size: number;
  order: string[];
  rgba8_hex: Record<string, string>;
}
const P = palettes as PaletteFile;

export const PALETTE_ORDER: readonly string[] = P.order;

/** Stacked 256 × N RGBA8 bytes in `order`. */
export function paletteBytes(): Uint8Array {
  const out = new Uint8Array(256 * 4 * P.order.length);
  P.order.forEach((name, row) => {
    const hex = P.rgba8_hex[name] ?? "";
    for (let i = 0; i < 256 * 4; i++) out[row * 1024 + i] = parseInt(hex.substr(i * 2, 2), 16) || 0;
  });
  return out;
}

/** v coordinate of the palette row centre (MeshParams.palette_v etc.). */
export function paletteV(name: string): number {
  const row = Math.max(P.order.indexOf(name), 0);
  return (row + 0.5) / P.order.length;
}

/** CSS colour of palette `name` at t ∈ [0,1] (for legends and HTML overlays). */
export function paletteCss(name: string, t: number): string {
  const hex = P.rgba8_hex[name] ?? P.rgba8_hex[P.order[0]!]!;
  const i = Math.round(Math.min(Math.max(t, 0), 1) * 255) * 8;
  return `#${hex.substr(i, 6)}`;
}
