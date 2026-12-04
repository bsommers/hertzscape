// `r` / Record button (cap:record). Attached to a server started with `--record-dir`, the server records
// the raw input samples of the source (control op `record`, file named by the server); when the server
// refuses (403 / `forbidden`: recording disabled) or is too old to know `record`, the viewer records the
// analyzed GLF1 frames it receives into a `.glfs` file instead (downloaded in a browser, saved through
// the preload bridge in Electron).
import { useCallback, useRef, useState } from "react";
import { GlfsRecorder, downloadRecording, recordingName } from "../data/recorder";
import { RECORD_DISABLED, serverRecord } from "../data/serverApi";
import { ServerError, type SourceHandle } from "../data/sources";
import type { RecordAction, RecordingInfo as ServerRecording } from "../proto/control";
import type { HertzscapeStream } from "../data/useHertzscapeStream";
import { getBridge } from "./electron";

export type RecordMode = "off" | "client" | "server";

export interface RecordingInfo {
  mode: "client" | "server";
  name: string | null;
  bytes: number;
  frames: number;
}

export interface Recording {
  mode: RecordMode;
  toggle: () => void;
  /** Last finished recording (test hook). */
  last: () => RecordingInfo | null;
  /** Frames captured so far by the client-side recorder. */
  frames: () => number;
}

export function useRecording(hs: HertzscapeStream): Recording {
  const [mode, setMode] = useState<RecordMode>("off");
  const modeRef = useRef<RecordMode>("off");
  const busy = useRef(false);
  const rec = useRef<GlfsRecorder | null>(null);
  const srv = useRef<{ handle: SourceHandle; streamId: number } | null>(null);
  const last = useRef<RecordingInfo | null>(null);
  const hsRef = useRef(hs);
  hsRef.current = hs;

  const set = (m: RecordMode) => {
    modeRef.current = m;
    setMode(m);
  };
  const note = (message: string, state: "running" | "error" = "running") => hsRef.current.setStatus({ state, message });

  const startClient = () => {
    const r = new GlfsRecorder();
    rec.current = r;
    hsRef.current.store.rawTap = (bytes, id) => {
      r.push(bytes, id);
    };
    set("client");
  };

  const stopClient = async () => {
    const r = rec.current;
    rec.current = null;
    hsRef.current.store.rawTap = null;
    set("off");
    if (!r) return;
    const bytes = r.finish();
    const info: RecordingInfo = { mode: "client", name: null, bytes: bytes.byteLength, frames: r.frames };
    last.current = info;
    if (r.frames === 0) {
      note("record: no frames captured", "error");
      return;
    }
    const bridge = getBridge();
    if (bridge?.saveRecording) {
      const path = await bridge.saveRecording(bytes).catch((e: unknown) => {
        note(`record: ${e instanceof Error ? e.message : String(e)}`, "error");
        return null;
      });
      info.name = path ?? null;
      if (path) note(`recorded ${r.frames} frames → ${path}`);
      return;
    }
    info.name = downloadRecording(bytes, recordingName());
    note(`recorded ${r.frames} frames → ${info.name}${r.full ? " (size cap reached)" : ""}`);
  };

  /** Control-channel `record` (REST `POST /api/record` when the handle has no socket op). null = unsupported. */
  const callServer = async (h: SourceHandle, action: RecordAction, streamId: number): Promise<ServerRecording | null> => {
    if (h.record) {
      try {
        return await h.record(action, streamId);
      } catch (e) {
        if (e instanceof ServerError && (e.code === "forbidden" || e.code === "unauthorized")) throw new Error(RECORD_DISABLED);
        if (e instanceof ServerError && e.code === "bad_request") return null; // server predates `record`
        throw e;
      }
    }
    if (!h.conn) return null;
    const r = await serverRecord(h.conn, action, streamId);
    if (!r.supported) return null;
    if (r.ok) return r.recording;
    throw new Error(r.disabled ? RECORD_DISABLED : r.message);
  };

  const toggle = useCallback(() => {
    if (busy.current) return;
    busy.current = true;
    const cur = modeRef.current;
    const ids = () => [...hsRef.current.store.streams.keys()];
    void (async () => {
      try {
        if (cur === "client") {
          await stopClient();
        } else if (cur === "server") {
          const s = srv.current;
          srv.current = null;
          set("off");
          if (!s) return;
          s.handle.onRecording = null;
          try {
            const r = await callServer(s.handle, "stop", s.streamId);
            if (r) {
              last.current = { mode: "server", name: r.file, bytes: r.bytes, frames: r.samples };
              note(`server recorded ${r.seconds.toFixed(1)} s → ${r.file}`);
            }
          } catch (e) {
            note(`record: ${e instanceof Error ? e.message : String(e)}`, "error");
          }
        } else {
          const h = hsRef.current.serverHandle();
          const id = ids().sort((a, b) => a - b)[0];
          if (h && id !== undefined) {
            try {
              const r = await callServer(h, "start", id);
              if (r) {
                srv.current = { handle: h, streamId: id };
                h.onRecording = (info) => {
                  // The server stopped it on its own (duration/size cap, end of stream).
                  if (info.active || srv.current?.handle !== h) return;
                  srv.current = null;
                  h.onRecording = null;
                  set("off");
                  last.current = { mode: "server", name: info.file, bytes: info.bytes, frames: info.samples };
                  note(`server recording stopped (${info.message ?? "stopped"}) → ${info.file}`);
                };
                set("server");
                note(`server recording → ${r.file}`);
                return;
              }
            } catch (e) {
              // Refused (e.g. recording disabled): record the frames this viewer receives instead.
              note(`${e instanceof Error ? e.message : String(e)}; recording .glfs locally`, "error");
            }
          }
          startClient();
        }
      } finally {
        busy.current = false;
      }
    })();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  return { mode, toggle, last: () => last.current, frames: () => rec.current?.frames ?? 0 };
}
