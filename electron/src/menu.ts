// Native application menu. Bare-key accelerators (1-7, M) are shown but not registered so the web
// viewer's own keyboard handling keeps working; clicking the item forwards the action instead.
import { Menu, type MenuItemConstructorOptions } from "electron";
import type { MenuAction } from "./channels";

export interface MenuHandlers {
  openFile(): void;
  saveSnapshot(): void;
  about(): void;
  send(action: MenuAction): void;
}

// Must match web/src/plugins/index.ts NEON_PLUGINS order (keys 1-7 select VIEW_ORDER[0..6]).
const VIEW_LABELS = ["Mesh 3D", "Waterfall", "Strip", "Spectrum", "Scope", "Constellation", "Tunnel"];

export function buildMenu(h: MenuHandlers): Menu {
  const isMac = process.platform === "darwin";
  const template: MenuItemConstructorOptions[] = [
    ...(isMac ? [{ role: "appMenu" as const }] : []),
    {
      label: "&File",
      submenu: [
        { label: "Open…", accelerator: "CmdOrCtrl+O", click: () => h.openFile() },
        { label: "Open Server URL…", click: () => h.send("open-server-url") },
        { type: "separator" },
        { label: "Save Snapshot", accelerator: "CmdOrCtrl+S", click: () => h.saveSnapshot() },
        { label: "Start/Stop Recording", accelerator: "R", registerAccelerator: false, click: () => h.send("record") },
        { type: "separator" },
        { label: "Quit", accelerator: "CmdOrCtrl+Q", role: "quit" },
      ],
    },
    {
      label: "&View",
      submenu: [
        ...VIEW_LABELS.map(
          (label, i): MenuItemConstructorOptions => ({
            label: `${i + 1}  ${label}`,
            accelerator: String(i + 1),
            registerAccelerator: false,
            click: () => h.send(`view-${i + 1}` as MenuAction),
          }),
        ),
        { type: "separator" },
        { label: "Add Mesh", accelerator: "M", registerAccelerator: false, click: () => h.send("add-mesh") },
        { type: "separator" },
        { label: "Toggle Fullscreen", accelerator: "F11", role: "togglefullscreen" },
        ...(process.env.HERTZSCAPE_DEVTOOLS === "1" ? [{ role: "toggleDevTools" as const }] : []),
      ],
    },
    {
      label: "&Help",
      submenu: [{ label: "About Hertzscape", click: () => h.about() }],
    },
  ];
  return Menu.buildFromTemplate(template);
}
