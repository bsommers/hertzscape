// Waterfall (waterfall.wgsl): x = frequency (display axis), y = time (top = newest).
import { DEFAULT_COLS } from "../data/store";
import { useFrame, useThree } from "@react-three/fiber";
import { useEffect, useMemo, useRef } from "react";
import { freqTicks, formatHzShort, hzToAxis } from "../data/resample";
import { useRig, NeonCanvas } from "../gl/NeonCanvas";
import { HistoryTexture } from "../gl/textures";
import { paletteV } from "../theme/palette";
import { makeNeonPlugin, type ViewProps } from "./common";
import { makeRingQuad } from "./objects";
import { Graticule, useTicker, type Margins } from "./overlay";
import { bindingAxis, pxRectToNdc, scrollFrac } from "./viewkit";

export const WF_COLS = DEFAULT_COLS;
export const WF_ROWS = 256;
const M: Margins = { left: 8, right: 8, top: 6, bottom: 18 };

function WaterfallQuad({ store, streamId, palette, width, height }: { store: ViewProps["store"]; streamId: number; palette: string; width: number; height: number }) {
  const rig = useRig();
  const { gl } = useThree();
  const tex = useRef<HistoryTexture | null>(null);
  const q = useMemo(() => makeRingQuad(rig, "waterfall", "WaterfallParams"), [rig]);
  useEffect(() => () => q.mat.dispose(), [q]);
  useFrame(() => {
    const s = store.stream(streamId);
    if (!s || s.bins === 0) {
      q.mesh.visible = false;
      return;
    }
    const ch = s.channel(bindingAxis(s), WF_COLS, WF_ROWS);
    if (tex.current?.ring !== ch.ring) {
      tex.current?.dispose();
      tex.current = new HistoryTexture(ch.ring);
      q.mat.setTexture("history", tex.current.texture);
    }
    tex.current.sync(gl);
    q.params
      .set("rect", pxRectToNdc(width, height, M.left, M.top, M.right, M.bottom))
      .set("db_min", s.range.dbMin + 24)
      .set("db_max", s.range.dbMax)
      .set("scroll_frac", scrollFrac(store, s))
      .set("palette_v", paletteV(palette))
      .setU32("head", Math.max(ch.ring.head, 0))
      .setU32("rows", ch.ring.rows)
      .setU32("bins", ch.ring.width)
      .set("gain", 1.0);
    q.mesh.visible = true;
  });
  return <primitive object={q.mesh} />;
}

function WaterfallView({ store, config, width, height, theme }: ViewProps) {
  useTicker(2);
  const id = config.streamId ?? 0;
  const s = store.stream(id);
  const axis = s && s.bins > 0 ? bindingAxis(s) : null;
  const xs = axis ? freqTicks(axis, 6).map((f) => ({ pos: hzToAxis(f, axis), label: formatHzShort(f) })) : [];
  const secs = s ? (WF_ROWS * s.rowPeriod).toFixed(1) : "0";
  return (
    <div style={{ position: "absolute", inset: 0 }}>
      <NeonCanvas label={`Waterfall spectrogram of ${s?.info.label ?? `stream ${id}`}`} time={() => store.clock.t} dpr={config.dpr} bloom={{ threshold: 0.85, intensity: 0.6, grain: 0.012 }}>
        <WaterfallQuad store={store} streamId={id} palette={config.palette ?? "tron-ice"} width={width} height={height} />
      </NeonCanvas>
      <Graticule width={width} height={height} m={M} xs={xs} ys={[]} color={theme.accent} text={theme.muted} font={theme.font} />
      <span className="corner-tag" style={{ color: theme.muted }}>
        ▲ now · {secs}s ▼
      </span>
    </div>
  );
}

export const waterfallPlugin = makeNeonPlugin("waterfall", "Waterfall", (d) => `Waterfall spectrogram, ${d.source}`, WaterfallView);
