// Top bar: wordmark, source picker (Demo / Mic / File / Server URL), analysis settings, actions.
import { useEffect, useState } from "react";
import { AVERAGING, FFT_SIZES, PALETTES, WINDOWS, parseZoom, type AveragingName, type PaletteName, type WindowName } from "../data/config";
import type { HertzscapeStream } from "../data/useHertzscapeStream";
import type { RecordMode } from "./useRecording";
import { paletteCss } from "../theme/palette";

const WIN_LABEL: Record<string, string> = { hann: "Hann", hamming: "Hamming", blackman: "Blackman", blackman_harris: "Blackman-Harris", flat_top: "Flat-top", rect: "Rect" };
const AVG_LABEL: Record<string, string> = { exponential: "Exp α .35", none: "None", peak_hold: "Peak hold", max_decay: "Max-decay" };

/** Zoom FFT band "CENTER:SPAN" (e.g. 10k:1k); applied on Enter/blur, empty = full band (T14). */
function ZoomInput(p: { value: string; onApply: (zoom: string) => void }) {
  const [text, setText] = useState(p.value);
  // Follow z / Z, so a later blur does not re-apply stale text.
  useEffect(() => setText(p.value), [p.value]);
  const valid = parseZoom(text) !== undefined;
  const apply = () => {
    if (valid && text.trim() !== p.value) p.onApply(text.trim());
  };
  return (
    <form
      className="zoom"
      onSubmit={(e) => {
        e.preventDefault();
        apply();
      }}
    >
      <label>
        Zoom
        <input
          aria-label="Zoom center:span"
          aria-invalid={!valid}
          placeholder="center:span"
          title="Zoom FFT: CENTER:SPAN in Hz, k/M suffixes (e.g. 10k:1k). Empty = full band."
          value={text}
          size={11}
          spellCheck={false}
          onChange={(e) => setText(e.target.value)}
          onBlur={apply}
        />
      </label>
    </form>
  );
}

export function TopBar(p: { hs: HertzscapeStream; onOpenFile: () => void; onAddMesh: () => void; meshCount: number; onSnapshot: () => void; onHelp: () => void; defaultServer: string; onSources: () => void; onPipeline: () => void; onRecord: () => void; recording: RecordMode }) {
  const { hs } = p;
  const [server, setServer] = useState(p.defaultServer);
  const s = hs.settings;
  const st = hs.status;
  return (
    <header className="topbar">
      <h1 className="wordmark" aria-label="Hertzscape">
        <span className="wm-glow">HERTZ</span>
        <span className="wm-alt">SCAPE</span>
      </h1>
      <nav className="seg" aria-label="Signal source">
        <button aria-pressed={hs.kind === "demo"} onClick={hs.openDemo}>
          Demo
        </button>
        <button aria-pressed={hs.kind === "mic"} onClick={hs.openMic}>
          Mic
        </button>
        <button aria-pressed={hs.kind === "file"} onClick={p.onOpenFile} title="Open file (o) — or drop one anywhere">
          File…
        </button>
        <form
          className="server"
          onSubmit={(e) => {
            e.preventDefault();
            hs.openServer(server);
          }}
        >
          <input aria-label="Server URL" placeholder="ws://127.0.0.1:7878/ws" value={server} onChange={(e) => setServer(e.target.value)} spellCheck={false} />
          <button type="submit" aria-pressed={hs.kind === "server"}>
            Attach
          </button>
        </form>
      </nav>
      <div className="controls">
        <label>
          FFT
          <select aria-label="FFT size" value={s.fftSize} onChange={(e) => hs.setSettings({ ...s, fftSize: Number(e.target.value) })}>
            {FFT_SIZES.map((n) => (
              <option key={n} value={n}>
                {n}
              </option>
            ))}
          </select>
        </label>
        <label>
          Window
          <select aria-label="Window function" value={s.window} onChange={(e) => hs.setSettings({ ...s, window: e.target.value as WindowName })}>
            {WINDOWS.map((w) => (
              <option key={w} value={w}>
                {WIN_LABEL[w]}
              </option>
            ))}
          </select>
        </label>
        <label>
          Avg
          <select aria-label="Averaging" value={s.averaging} onChange={(e) => hs.setSettings({ ...s, averaging: e.target.value as AveragingName })}>
            {AVERAGING.map((a) => (
              <option key={a} value={a}>
                {AVG_LABEL[a]}
              </option>
            ))}
          </select>
        </label>
        <ZoomInput value={s.zoom} onApply={(zoom) => hs.setSettings({ ...s, zoom })} />
        <label>
          <i className="swatch" style={{ background: `linear-gradient(90deg, ${[0.1, 0.4, 0.7, 1].map((t) => paletteCss(s.palette, t)).join(",")})` }} />
          <select aria-label="Palette" value={s.palette} onChange={(e) => hs.setSettings({ ...s, palette: e.target.value as PaletteName })}>
            {PALETTES.map((n) => (
              <option key={n} value={n}>
                {n}
              </option>
            ))}
          </select>
        </label>
      </div>
      <div className="actions">
        <button aria-pressed={hs.paused} onClick={() => hs.setPaused(!hs.paused)} title="Pause / resume (space)">
          {hs.paused ? "▶ Resume" : "❚❚ Pause"}
        </button>
        <button onClick={p.onAddMesh} title="Add a mesh bound to another stream or band (m)" disabled={p.meshCount >= 4}>
          + Mesh <small>{p.meshCount}/4</small>
        </button>
        <button onClick={p.onSnapshot} title="Snapshot PNG (s)">
          ⎙ PNG
        </button>
        <button className="rec" aria-pressed={p.recording !== "off"} onClick={p.onRecord} title={p.recording === "off" ? "Record frames to .glfs (r)" : `Stop recording (${p.recording}) (r)`}>
          {p.recording === "off" ? "● Rec" : "■ Stop"}
        </button>
        <button onClick={p.onSources} title="List sources">
          Sources
        </button>
        <button onClick={p.onPipeline} title="Processing pipeline diagram (d2)">
          Pipeline
        </button>
        <button onClick={p.onHelp} title="Keyboard help (?)" aria-label="Keyboard help">
          ?
        </button>
      </div>
      <div className={`status st-${st.state}`} role="status" aria-live="polite">
        <i />
        <span>{st.state === "idle" ? "…" : st.message || st.state}</span>
      </div>
    </header>
  );
}
