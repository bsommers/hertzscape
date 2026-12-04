// SVG / HTML overlays (graticules, axis labels) drawn over the GL canvases.
import { useEffect, useState } from "react";
import type { GridlineStore } from "../data/store";

/** Re-render at `hz` (for slowly changing overlay text). */
export function useTicker(hz: number): number {
  const [n, setN] = useState(0);
  useEffect(() => {
    const id = setInterval(() => setN((x) => x + 1), 1000 / hz);
    return () => clearInterval(id);
  }, [hz]);
  return n;
}

export interface Margins {
  left: number;
  right: number;
  top: number;
  bottom: number;
}

export function plotBox(width: number, height: number, m: Margins) {
  return { x: m.left, y: m.top, w: Math.max(width - m.left - m.right, 1), h: Math.max(height - m.top - m.bottom, 1) };
}

export function Graticule(props: {
  width: number;
  height: number;
  m: Margins;
  xs: { pos: number; label: string }[];
  ys: { pos: number; label: string }[];
  color: string;
  text: string;
  font: string;
  /** Show the label of the y lines on the left. */
  yLabels?: boolean;
}) {
  const b = plotBox(props.width, props.height, props.m);
  return (
    <svg className="graticule" width={props.width} height={props.height} aria-hidden="true" style={{ position: "absolute", inset: 0, pointerEvents: "none" }}>
      <rect x={b.x + 0.5} y={b.y + 0.5} width={b.w - 1} height={b.h - 1} fill="none" stroke={props.color} strokeOpacity={0.5} />
      {props.xs.map((t, i) => {
        const x = b.x + t.pos * b.w;
        return (
          <g key={`x${i}`}>
            <line x1={x} x2={x} y1={b.y} y2={b.y + b.h} stroke={props.color} strokeOpacity={0.22} strokeDasharray="2 4" />
            <text x={x} y={b.y + b.h + 12} fill={props.text} fontSize={10} fontFamily={props.font} textAnchor="middle">
              {t.label}
            </text>
          </g>
        );
      })}
      {props.ys.map((t, i) => {
        const y = b.y + (1 - t.pos) * b.h;
        return (
          <g key={`y${i}`}>
            <line x1={b.x} x2={b.x + b.w} y1={y} y2={y} stroke={props.color} strokeOpacity={0.18} strokeDasharray="2 4" />
            {props.yLabels !== false && (
              <text x={b.x - 4} y={y + 3} fill={props.text} fontSize={10} fontFamily={props.font} textAnchor="end">
                {t.label}
              </text>
            )}
          </g>
        );
      })}
    </svg>
  );
}

export function streamOrNull(store: GridlineStore, id: number) {
  return store.stream(id) ?? null;
}
