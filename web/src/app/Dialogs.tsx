// Sources picker (cap:list-sources) and pipeline diagram (cap:pipeline-d2) dialogs.
// The diagram is drawn as React-built SVG elements (no innerHTML, no eval): safe under the Electron CSP.
import { useEffect, useMemo, useRef, useState } from "react";
import type { SourceEntry } from "../data/catalog";
import { CLASS_STYLE, LAYOUT, layoutPipeline, parseD2, type PipelineLayout } from "../pipeline/d2";

function useEscape(onClose: () => void) {
  useEffect(() => {
    const k = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", k);
    return () => window.removeEventListener("keydown", k);
  }, [onClose]);
}

export function SourcesDialog(p: { load: () => Promise<SourceEntry[]>; attached: boolean; onPick: (e: SourceEntry) => void; onClose: () => void }) {
  const [items, setItems] = useState<SourceEntry[] | null>(null);
  const [err, setErr] = useState<string | null>(null);
  useEscape(p.onClose);
  useEffect(() => {
    let live = true;
    p.load().then(
      (v) => live && setItems(v),
      (e: unknown) => live && setErr(e instanceof Error ? e.message : String(e)),
    );
    return () => {
      live = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  return (
    <div className="modal" role="dialog" aria-modal="true" aria-labelledby="sources-title" onClick={(e) => e.target === e.currentTarget && p.onClose()}>
      <div className="help sources">
        <h2 id="sources-title">{p.attached ? "Server sources" : "Sources"}</h2>
        {err && <p className="err">list_sources failed: {err}</p>}
        {!items && !err && <p>…</p>}
        {items && (
          <ul aria-label="Available sources" data-testid="source-list">
            {items.length === 0 && <li className="muted">no sources</li>}
            {items.map((it) => (
              <li key={it.key}>
                <button onClick={() => p.onPick(it)} data-source={it.key}>
                  <span className="src-label">{it.label}</span>
                  <small>{it.detail}</small>
                </button>
              </li>
            ))}
          </ul>
        )}
        <div className="modal-actions">
          <button onClick={p.onClose}>Close</button>
        </div>
      </div>
    </div>
  );
}

function PipelineSvg({ layout }: { layout: PipelineLayout }) {
  return (
    <svg
      xmlns="http://www.w3.org/2000/svg"
      role="img"
      aria-label="Processing pipeline diagram"
      data-testid="pipeline-svg"
      width={layout.width}
      height={layout.height}
      viewBox={`0 0 ${layout.width} ${layout.height}`}
      style={{ background: "#02040a" }}
    >
      <defs>
        {["wire", "wire_out"].map((c) => (
          <marker key={c} id={`arrow-${c}`} viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse">
            <path d="M0,0 L10,5 L0,10 z" fill={CLASS_STYLE[c]!.stroke} />
          </marker>
        ))}
      </defs>
      {layout.edges.map((e, i) => {
        const st = CLASS_STYLE[e.cls] ?? CLASS_STYLE.wire!;
        const pts = e.points.map(([x, y]) => `${x},${y}`).join(" ");
        const [mx, my] = e.points[1]!;
        const [, y2] = e.points[2]!;
        return (
          <g key={`e${i}`} className="pl-edge" data-from={e.from} data-to={e.to}>
            <polyline points={pts} fill="none" stroke={st.stroke} strokeWidth={2} markerEnd={`url(#arrow-${e.cls === "wire_out" ? "wire_out" : "wire"})`} />
            {e.label && (
              <text x={mx} y={(my + y2) / 2 - 4} fill={st.text} fontSize={10} textAnchor="middle" fontFamily="monospace">
                {e.label}
              </text>
            )}
          </g>
        );
      })}
      {layout.nodes.map((n) => {
        const st = CLASS_STYLE[n.cls] ?? CLASS_STYLE.idle!;
        const lines = n.label.split("\n");
        return (
          <g key={n.id} className="pl-node" data-id={n.id} data-class={n.cls}>
            <rect x={n.x} y={n.y} width={n.w} height={n.h} rx={n.cls === "source" || n.cls === "source_down" ? 12 : 4} fill={st.fill} stroke={st.stroke} strokeWidth={2} strokeDasharray={st.dash} />
            {lines.map((l, i) => (
              <text key={i} x={n.x + n.w / 2} y={n.y + LAYOUT.padY + (i + 0.8) * LAYOUT.lineH} fill={i === 0 ? st.stroke : st.text} fontSize={11} textAnchor="middle" fontFamily="monospace">
                {l}
              </text>
            ))}
          </g>
        );
      })}
    </svg>
  );
}

export function PipelineDialog(p: { load: () => Promise<string>; attached: boolean; onClose: () => void }) {
  const [text, setText] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const box = useRef<HTMLDivElement>(null);
  useEscape(p.onClose);
  useEffect(() => {
    let live = true;
    p.load().then(
      (t) => live && setText(t),
      (e: unknown) => live && setErr(e instanceof Error ? e.message : String(e)),
    );
    return () => {
      live = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  const layout = useMemo(() => (text === null ? null : layoutPipeline(parseD2(text))), [text]);
  const saveSvg = () => {
    const svg = box.current?.querySelector("svg");
    if (!svg) return;
    const url = URL.createObjectURL(new Blob([new XMLSerializer().serializeToString(svg)], { type: "image/svg+xml" }));
    const a = document.createElement("a");
    a.href = url;
    a.download = "hertzscape-pipeline.svg";
    a.click();
    setTimeout(() => URL.revokeObjectURL(url), 10_000);
  };
  return (
    <div className="modal" role="dialog" aria-modal="true" aria-labelledby="pipeline-title" onClick={(e) => e.target === e.currentTarget && p.onClose()}>
      <div className="help pipeline">
        <h2 id="pipeline-title">Pipeline {p.attached ? "· server" : "· this viewer"}</h2>
        {err && <p className="err">pipeline: {err}</p>}
        {!text && !err && <p>…</p>}
        {layout && (
          <div className="pipeline-svg" ref={box}>
            <PipelineSvg layout={layout} />
          </div>
        )}
        {text !== null && (
          <details>
            <summary>D2 source</summary>
            <pre data-testid="pipeline-d2">{text}</pre>
          </details>
        )}
        <div className="modal-actions">
          <button
            disabled={text === null}
            onClick={() => {
              if (text === null) return;
              void navigator.clipboard?.writeText(text).then(
                () => setCopied(true),
                () => setCopied(false),
              );
            }}
          >
            {copied ? "Copied" : "Copy D2"}
          </button>
          <button disabled={!layout} onClick={saveSvg}>
            Save SVG
          </button>
          <button onClick={p.onClose}>Close</button>
        </div>
      </div>
    </div>
  );
}
