// The "tron" look from the generated theme.json (single source: theme/tron.json), as a lumagrid
// ThemeDefinition for the native widgets and as raw tokens for the GL views.
import type { ThemeDefinition } from "lumagrid";
import theme from "../gen/theme.json";

export interface TronTokens {
  name: string;
  background: string;
  fog: { color: string; density: number };
  grid: { floor: string; major: string; minor: string; glow: number };
  palettes: Record<string, string[]>;
  accents: { cyan: string; magenta: string; amber: string; lime: string };
  bloom: { threshold: number; intensity: number; radius: number };
  scanline: { opacity: number; grain: number };
  text: { primary: string; muted: string; font: string };
}

export const TRON = theme as TronTokens;

/** sRGB hex → linear rgb triple (for shader uniforms). */
export function hexToLinear(hex: string): [number, number, number] {
  const n = parseInt(hex.replace("#", ""), 16);
  const c = [(n >> 16) & 255, (n >> 8) & 255, n & 255].map((v) => {
    const x = v / 255;
    return x <= 0.04045 ? x / 12.92 : Math.pow((x + 0.055) / 1.055, 2.4);
  });
  return [c[0]!, c[1]!, c[2]!];
}

const FONT = `"JetBrains Mono Variable", ${TRON.text.font}`;

/** lumagrid ThemeDefinition "tron" built from the generated tokens. */
export const tronTheme: ThemeDefinition = {
  name: "tron",
  colors: {
    categorical: [
      TRON.accents.cyan,
      TRON.accents.magenta,
      TRON.accents.amber,
      TRON.accents.lime,
      "#8a7dff",
      "#ff6a00",
      "#9ff6ff",
      "#fff27a",
    ],
    sequential: TRON.palettes["tron-ice"]!.slice(0, 6),
    diverging: ["#00d5ff", "#0077a8", "#030a18", "#b33000", "#ff2fb4"],
  },
  typography: {
    fontFamily: FONT,
    fontSizeBase: "12px",
    fontSizeSm: "11px",
    fontSizeLg: "12px",
    fontWeightNormal: 400,
    fontWeightBold: 600,
    lineHeight: 1.35,
  },
  spacing: { base: 4, xs: "4px", sm: "8px", md: "12px", lg: "16px", xl: "24px" },
  surface: {
    background: "rgba(3, 9, 20, 0.92)",
    surface: "rgba(6, 18, 34, 0.95)",
    border: "rgba(24, 224, 255, 0.22)",
    borderRadius: "3px",
    shadowSm: "0 0 0 1px rgba(24,224,255,0.05), 0 0 18px rgba(24,224,255,0.08)",
    shadowMd: "0 0 24px rgba(24,224,255,0.18)",
  },
  text: { primary: TRON.text.primary, secondary: TRON.text.muted, disabled: "#2c4656", inverse: "#02040a" },
};
