// Electron shell bridge (electron/preload: contextBridge `window.hertzscape`). Absent in a plain
// browser; every use is guarded so the web build behaves the same without it.
export interface HertzscapeBridge {
  getConnection(): Promise<{ wsUrl: string; token: string | null }>;
  openFile(): Promise<{ path: string; name: string; streamIds: number[] } | null>;
  saveSnapshot(pngBytes: Uint8Array): Promise<unknown> | void;
  /** Save a `.glfs` recording through a native Save dialog; resolves to the path (null = cancelled). Newer shells only. */
  saveRecording?(glfsBytes: Uint8Array): Promise<string | null>;
  onMenu(cb: (action: string) => void): (() => void) | void;
}

export function getBridge(): HertzscapeBridge | undefined {
  const b = (globalThis as { hertzscape?: unknown }).hertzscape;
  return b && typeof b === "object" && "getConnection" in b ? (b as HertzscapeBridge) : undefined;
}

/** Menu action names → keyboard-map equivalents. */
export function menuToKey(action: string): string | null {
  const m = /^view-([1-7])$/.exec(action);
  if (m) return m[1]!;
  switch (action) {
    case "open":
      return "o";
    case "snapshot":
      return "s";
    case "add-mesh":
      return "m";
    case "remove-mesh":
      return "x";
    case "pause":
      return " ";
    case "record":
      return "r";
    default:
      return null;
  }
}
