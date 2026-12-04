// Shared between main and preload. Every IPC channel the app uses is listed here; nothing else is
// handled in main and nothing else is reachable from the renderer.
export const CH = {
  getConnection: "hz:get-connection",
  openFile: "hz:open-file",
  saveSnapshot: "hz:save-snapshot",
  saveRecording: "hz:save-recording",
  menu: "hz:menu",
} as const;

/** Menu actions forwarded to the renderer through `onMenu`. */
export const MENU_ACTIONS = [
  "open-server-url",
  "file-opened",
  "view-1",
  "view-2",
  "view-3",
  "view-4",
  "view-5",
  "view-6",
  "view-7",
  "add-mesh",
  "record",
] as const;
export type MenuAction = (typeof MENU_ACTIONS)[number];

/** File types offered by File > Open (matches the sa-ingest readers). */
export const OPEN_EXTENSIONS = ["wav", "flac", "csv", "cf32", "cu8", "cs16", "sigmf-meta"] as const;

/** Upper bound for a snapshot PNG handed to main (64 MiB). */
export const MAX_SNAPSHOT_BYTES = 64 * 1024 * 1024;

/** Upper bound for a `.glfs` recording handed to main (256 MiB, the viewer's own cap). */
export const MAX_RECORDING_BYTES = 256 * 1024 * 1024;
/** Bounds of one GLF1 frame inside a recording (header length; sa_core::limits::MAX_WS_MESSAGE). */
export const GLF1_HEADER_LEN = 48;
export const MAX_GLF1_FRAME = 1 << 20;
export const GLF1_MAGIC = [0x47, 0x4c, 0x46, 0x31] as const; // "GLF1"

export const PNG_SIGNATURE = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a] as const;
