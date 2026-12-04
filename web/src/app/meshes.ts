// "+ mesh" bindings: each extra mesh binds another stream, then a frequency band of stream 0.
import { PALETTES } from "../data/config";
import type { GridlineStore } from "../data/store";
import type { MeshBinding } from "../plugins/common";

export interface MeshSlot {
  streamId: number;
  band?: [number, number];
}

export const MAX_MESH_SLOTS = 4;

function same(a: MeshSlot, b: MeshSlot): boolean {
  return a.streamId === b.streamId && (a.band?.[0] ?? -1) === (b.band?.[0] ?? -1) && (a.band?.[1] ?? -1) === (b.band?.[1] ?? -1);
}

/** Candidate slots in order: every stream (full span), then low/mid/high bands of the first stream. */
export function candidateSlots(streams: { id: number; sampleRate: number; complex: boolean }[]): MeshSlot[] {
  const sorted = [...streams].sort((a, b) => a.id - b.id);
  const out: MeshSlot[] = sorted.map((s) => ({ streamId: s.id }));
  const first = sorted[0];
  if (first && !first.complex && first.sampleRate > 0) {
    const ny = first.sampleRate / 2;
    out.push({ streamId: first.id, band: [20, 500] }, { streamId: first.id, band: [500, 4000] }, { streamId: first.id, band: [4000, ny] });
  }
  return out;
}

export function nextSlot(current: MeshSlot[], candidates: MeshSlot[]): MeshSlot | null {
  if (current.length >= MAX_MESH_SLOTS) return null;
  return candidates.find((c) => !current.some((x) => same(x, c))) ?? null;
}

export function slotsFromStore(store: GridlineStore): MeshSlot[] {
  return candidateSlots([...store.streams.values()].map((s) => ({ id: s.info.id, sampleRate: s.info.sampleRate, complex: s.info.complex })));
}

/** Palettes rotate from the selected one so every mesh is distinguishable. */
export function bindingsFor(slots: MeshSlot[], palette: string): MeshBinding[] {
  const base = Math.max(PALETTES.indexOf(palette as (typeof PALETTES)[number]), 0);
  const rot = [0, 2, 1];
  return slots.map((s, i) => ({ ...s, palette: PALETTES[(base + rot[i % 3]!) % PALETTES.length]! }));
}
