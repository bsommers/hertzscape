// Source picker entries (cap:list-sources). Standalone: the built-in generators, the microphone and a
// file; attached: whatever the server lists for the control op `list_sources`.
import type { SourceInfo } from "../proto/control";
import { fmtHz } from "../pipeline/d2";
import { DEMO_LABELS, type DemoSet } from "./sources";

export type SourceAction = { type: "demo"; set: DemoSet } | { type: "mic" } | { type: "file" } | { type: "open"; uri: string };

export interface SourceEntry {
  key: string;
  label: string;
  detail: string;
  action: SourceAction;
}

export function localSourceEntries(): SourceEntry[] {
  return [
    { key: "demo", label: DEMO_LABELS.both, detail: "generator · 48 kHz real + 250 kS/s IQ", action: { type: "demo", set: "both" } },
    { key: "demo-audio", label: DEMO_LABELS.audio, detail: "generator · 48 kHz · real", action: { type: "demo", set: "audio" } },
    { key: "demo-iq", label: DEMO_LABELS.iq, detail: "generator · 250 kHz · complex IQ", action: { type: "demo", set: "iq" } },
    { key: "mic", label: "Microphone", detail: "audio input (asks for permission)", action: { type: "mic" } },
    { key: "file", label: "File…", detail: "WAV · FLAC · MP3 · OGG · CSV · cf32 · cu8", action: { type: "file" } },
  ];
}

const KIND_LABEL: Record<string, string> = { web_socket: "websocket", rtl_tcp: "rtl_tcp" };

/** Server `sources` items → entries; ids are source URIs the server accepts in `open`. Duplicate ids are dropped. */
export function serverSourceEntries(items: readonly SourceInfo[]): SourceEntry[] {
  const seen = new Set<string>();
  const out: SourceEntry[] = [];
  for (const it of items) {
    if (!it || typeof it.id !== "string" || it.id === "" || seen.has(it.id)) continue;
    seen.add(it.id);
    const parts = [KIND_LABEL[it.kind] ?? String(it.kind), fmtHz(Number(it.sample_rate)), it.complex ? "complex IQ" : `real · ${it.channels} ch`];
    if (it.complex || (it.center_hz ?? 0) !== 0) parts.push(`fc ${fmtHz(Number(it.center_hz))}`);
    if (it.seekable && typeof it.duration_s === "number") parts.push(`${it.duration_s.toFixed(1)} s`);
    out.push({ key: `srv:${it.id}`, label: it.id, detail: parts.join(" · "), action: { type: "open", uri: it.id } });
  }
  return out;
}
