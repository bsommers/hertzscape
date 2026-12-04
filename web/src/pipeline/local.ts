// Standalone-mode pipeline description: the in-page WASM lanes play the server's sources/analyzers,
// this viewer is the one client. Fed to `pipelineD2` so both modes produce the same D2 shape.
import { analyzerConfig, type ViewerSettings } from "../data/config";
import type { SourceKind as ViewerSourceKind } from "../data/sources";
import type { StreamInfo } from "../data/store";
import type { SourceKind } from "../proto/control";
import type { ClientDesc, PipelineDesc } from "./d2";

const KIND: Record<ViewerSourceKind, SourceKind> = { demo: "generator", mic: "audio", file: "file", server: "web_socket" };
const SCHEME: Record<ViewerSourceKind, string> = { demo: "demo", mic: "mic", file: "file", server: "ws" };

export function localPipelineDesc(p: {
  kind: ViewerSourceKind;
  streams: readonly StreamInfo[];
  settings: ViewerSettings;
  paused: boolean;
  client: ClientDesc["kind"];
}): PipelineDesc {
  const streams = [...p.streams].sort((a, b) => a.id - b.id);
  return {
    sources: streams.map((s) => {
      const cfg = analyzerConfig(p.settings, s.complex);
      return {
        uri: `${SCHEME[p.kind]}:${s.label}`,
        info: { kind: KIND[p.kind], sample_rate: s.sampleRate, center_hz: s.centerHz, channels: 1, complex: s.complex },
        stream_ids: [s.id],
        config: { fft_size: cfg.fft_size, window: cfg.window, overlap: cfg.overlap, output_rate_hz: cfg.output_rate_hz },
        state: p.paused ? "paused" : "running",
      };
    }),
    clients: [{ id: 0, kind: p.client, peer: "this viewer", streams: streams.map((s) => s.id), dropped: 0 }],
  };
}
