// Sandboxed preload: exposes the narrow `window.hertzscape` bridge and nothing else (E-02).
// Sandboxed preloads cannot require local files, so the channel names are repeated here; they must
// match src/channels.ts (tests/security.spec.ts checks the surface end to end).
import { contextBridge, ipcRenderer } from "electron";
import type { MenuAction } from "./channels";

const CH_GET_CONNECTION = "hz:get-connection";
const CH_OPEN_FILE = "hz:open-file";
const CH_SAVE_SNAPSHOT = "hz:save-snapshot";
const CH_SAVE_RECORDING = "hz:save-recording";
const CH_MENU = "hz:menu";
const MAX_SNAPSHOT_BYTES = 64 * 1024 * 1024;
const MAX_RECORDING_BYTES = 256 * 1024 * 1024;
const MENU_ACTIONS = new Set<string>([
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
]);

export interface Connection {
  wsUrl: string;
  token: string;
}

export interface OpenedFile {
  path: string;
  name: string;
  streamIds: number[];
}

const api = Object.freeze({
  getConnection: (): Promise<Connection> => ipcRenderer.invoke(CH_GET_CONNECTION),
  openFile: (): Promise<OpenedFile | null> => ipcRenderer.invoke(CH_OPEN_FILE),
  saveSnapshot: (png: Uint8Array): Promise<string | null> => {
    if (!(png instanceof Uint8Array) || png.byteLength === 0 || png.byteLength > MAX_SNAPSHOT_BYTES) {
      return Promise.reject(new TypeError("saveSnapshot expects non-empty PNG bytes (Uint8Array, <= 64 MiB)"));
    }
    return ipcRenderer.invoke(CH_SAVE_SNAPSHOT, png);
  },
  saveRecording: (glfs: Uint8Array): Promise<string | null> => {
    if (!(glfs instanceof Uint8Array) || glfs.byteLength === 0 || glfs.byteLength > MAX_RECORDING_BYTES) {
      return Promise.reject(new TypeError("saveRecording expects non-empty .glfs bytes (Uint8Array, <= 256 MiB)"));
    }
    return ipcRenderer.invoke(CH_SAVE_RECORDING, glfs);
  },
  onMenu: (cb: (action: MenuAction, payload?: unknown) => void): (() => void) => {
    if (typeof cb !== "function") throw new TypeError("onMenu expects a function");
    // Never hand the IpcRendererEvent (and its `sender`) to page code.
    const listener = (_e: unknown, action: unknown, payload: unknown) => {
      if (typeof action === "string" && MENU_ACTIONS.has(action)) cb(action as MenuAction, payload);
    };
    ipcRenderer.on(CH_MENU, listener);
    return () => {
      ipcRenderer.removeListener(CH_MENU, listener);
    };
  },
});

contextBridge.exposeInMainWorld("hertzscape", api);
