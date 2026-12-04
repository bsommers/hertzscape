// Strip plot (strip.wgsl): x = time (right = newest), one neon lane per frequency band.
import { useFrame, useThree } from "@react-three/fiber";
import { useEffect, useMemo, useRef } from "react";
import { formatHzShort } from "../data/resample";
import { NeonCanvas, useRig } from "../gl/NeonCanvas";
import { HistoryTexture } from "../gl/textures";
import { paletteV } from "../theme/palette";
import { makeNeonPlugin, type ViewProps } from "./common";
import { makeRingQuad } from "./objects";
import { Graticule, useTicker, type Margins } from "./overlay";
import { pxRectToNdc, scrollFrac } from "./viewkit";

const M: Margins = { left: 40, right: 8, top: 6, bottom: 16 };

function StripQuad({ store, streamId, palette, width, height }: { store: ViewProps["store"]; streamId: number; palette: string; width: number; height: number }) {
  const rig = useRig();
  const { gl } = useThree();
  const tex = useRef<HistoryTexture | null>(null);
  const q = useMemo(() => makeRingQuad(rig, "strip", "StripParams"), [rig]);
  useEffect(() => () => q.mat.dispose(), [q]);
  useFrame(() => {
    const s = store.stream(streamId);
    const ring = s?.bandsRing;
    if (!s || !ring) {
      q.mesh.visible = false;
      return;
    }
    if (tex.current?.ring !== ring) {
      tex.current?.dispose();
      tex.current = new HistoryTexture(ring);
      q.mat.setTexture("history", tex.current.texture);
    }
    tex.current.sync(gl);
    // Bands carry summed energy: lift the window by ~10 dB over the per-bin range.
    q.params
      .set("rect", pxRectToNdc(width, height, M.left, M.top, M.right, M.bottom))
      .set("db_min", s.range.dbMin + 38)
      .set("db_max", s.range.dbMax + 12)
      .set("scroll_frac", scrollFrac(store, s))
      .set("palette_v", paletteV(palette))
      .setU32("head", Math.max(ring.head, 0))
      .setU32("rows", ring.rows)
      .setU32("bands", ring.width)
      .set("gap", 0.22)
      .set("line_width", 1.6)
      .set("edge_gain", 2.4)
      .set("fill_gain", 0.22)
      .set("halo_px", 3);
    q.mesh.visible = true;
  });
  return <primitive object={q.mesh} />;
}

function StripView({ store, config, width, height, theme }: ViewProps) {
  useTicker(2);
  const id = config.streamId ?? 0;
  const s = store.stream(id);
  const centers = s?.bandCenters ?? [];
  const n = centers.length;
  const step = Math.max(1, Math.ceil(n / Math.max(1, Math.floor((height - 22) / 14))));
  const ys = centers.map((f, i) => ({ pos: (i + 0.5) / Math.max(n, 1), label: formatHzShort(f) })).filter((_, i) => i % step === 0);
  const secs = s ? WF_SECS(s.rowPeriod) : 0;
  const xs = [0, 0.25, 0.5, 0.75, 1].map((p) => ({ pos: p, label: p === 1 ? "now" : `-${((1 - p) * secs).toFixed(1)}s` }));
  return (
    <div style={{ position: "absolute", inset: 0 }}>
      <NeonCanvas label={`Strip plot of ${n} frequency bands over time`} time={() => store.clock.t} dpr={config.dpr} bloom={{ grain: 0.012, threshold: 0.85, intensity: 0.55 }}>
        <StripQuad store={store} streamId={id} palette={config.palette ?? "tron-ice"} width={width} height={height} />
      </NeonCanvas>
      <Graticule width={width} height={height} m={M} xs={xs} ys={ys} color={theme.accent} text={theme.muted} font={theme.font} />
    </div>
  );
}

const WF_SECS = (period: number) => 256 * period;

export const stripPlugin = makeNeonPlugin("strip", "Strip", (d) => `Band strip plot, ${d.source}`, StripView);
