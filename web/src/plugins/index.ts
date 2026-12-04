// Registers every Hertzscape view with lumagrid. Keys 1-7 select VIEW_ORDER[0..6].
import { registerPlugin } from "lumagrid";
import { nativeHeatmapPlugin, nativeTablePlugin } from "lumagrid/viz";
import { constellationPlugin } from "./constellation";
import { neonMesh3dPlugin } from "./neonMesh3d";
import { scopePlugin } from "./scope";
import { spectrum2dPlugin } from "./spectrum2d";
import { stripPlugin } from "./strip";
import { tunnelPlugin } from "./tunnel";
import { waterfallPlugin } from "./waterfall";

export const NEON_PLUGINS = [neonMesh3dPlugin, waterfallPlugin, stripPlugin, spectrum2dPlugin, scopePlugin, constellationPlugin, tunnelPlugin] as const;
export const VIEW_ORDER = NEON_PLUGINS.map((p) => p.id);

let done = false;
export function registerAll(): void {
  if (done) return;
  for (const p of NEON_PLUGINS) registerPlugin(p);
  registerPlugin(nativeTablePlugin);
  registerPlugin(nativeHeatmapPlugin);
  done = true;
}

export { constellationPlugin, neonMesh3dPlugin, scopePlugin, spectrum2dPlugin, stripPlugin, tunnelPlugin, waterfallPlugin };
