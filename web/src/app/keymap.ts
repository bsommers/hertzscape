// Keyboard map (contracts/surfaces.md, Keyboard column).
export type Action =
  | { type: "pause" }
  | { type: "view"; index: number }
  | { type: "addMesh" }
  | { type: "removeMesh" }
  | { type: "fft"; dir: 1 | -1 }
  | { type: "window" }
  | { type: "snapshot" }
  | { type: "open" }
  | { type: "seek"; dt: number }
  | { type: "zoom"; factor: number }
  | { type: "bandZoom"; in: boolean }
  | { type: "record" }
  | { type: "help" };

export interface KeyLike {
  key: string;
  ctrlKey?: boolean;
  metaKey?: boolean;
  altKey?: boolean;
  /** Tag name of the focused element (upper case), if any. */
  targetTag?: string;
}

export const KEY_HELP: [string, string][] = [
  ["space", "pause / resume"],
  ["1–7", "hero view: mesh, waterfall, strip, spectrum, scope, constellation, tunnel"],
  ["m / x", "add / remove mesh"],
  ["[ ]", "FFT size down / up"],
  ["w", "cycle window"],
  ["← →", "seek ±5 s (files, server)"],
  ["+ −", "zoom the 3D camera"],
  ["z Z", "zoom FFT band in / out"],
  ["s", "snapshot PNG"],
  ["o", "open file"],
  ["r", "start / stop recording (.glfs)"],
  ["?", "keyboard help"],
];

export function keyToAction(e: KeyLike): Action | null {
  if (e.ctrlKey || e.metaKey || e.altKey) return null;
  const tag = e.targetTag ?? "";
  if (tag === "INPUT" || tag === "SELECT" || tag === "TEXTAREA") return null;
  // Space and Enter keep their native meaning on buttons (keyboard activation).
  if (tag === "BUTTON" && (e.key === " " || e.key === "Enter")) return null;
  switch (e.key) {
    case " ":
    case "Spacebar":
      return { type: "pause" };
    case "m":
    case "M":
      return { type: "addMesh" };
    case "x":
    case "X":
      return { type: "removeMesh" };
    case "[":
      return { type: "fft", dir: -1 };
    case "]":
      return { type: "fft", dir: 1 };
    case "w":
    case "W":
      return { type: "window" };
    case "s":
    case "S":
      return { type: "snapshot" };
    case "o":
    case "O":
      return { type: "open" };
    case "r":
    case "R":
      return { type: "record" };
    case "ArrowLeft":
      return { type: "seek", dt: -5 };
    case "ArrowRight":
      return { type: "seek", dt: 5 };
    case "z":
      return { type: "bandZoom", in: true };
    case "Z":
      return { type: "bandZoom", in: false };
    case "?":
      return { type: "help" };
    case "+":
    case "=":
      return { type: "zoom", factor: 1 / 1.15 };
    case "-":
    case "_":
      return { type: "zoom", factor: 1.15 };
  }
  if (/^[1-7]$/.test(e.key)) return { type: "view", index: Number(e.key) - 1 };
  return null;
}
