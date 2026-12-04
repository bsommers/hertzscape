// cap:pipeline-d2 — the viewer's pipeline diagram: TS `pipelineD2` is byte-identical to the Rust
// generator (fixtures from `hertzscape pipeline --emit d2`), and its D2 parses/lays out as the
// linear sources → analyzers → streams → clients chain the SVG view draws.
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { DEFAULT_SETTINGS } from "../src/data/config";
import { layoutPipeline, parseD2, pipelineD2, type PipelineDesc } from "../src/pipeline/d2";
import { localPipelineDesc } from "../src/pipeline/local";

const FIX = join(dirname(fileURLToPath(import.meta.url)), "fixtures");
const fixture = (n: string) => readFileSync(join(FIX, n), "utf8");

const cfg = (fft_size: number, window: PipelineDesc["sources"][number]["config"]["window"], overlap: number) => ({ fft_size, window, overlap, output_rate_hz: 60 });

describe("cap:pipeline-d2 generator parity with sa-server d2.rs", () => {
  it("pd2_empty_matches_cli", () => {
    expect(pipelineD2({ sources: [], clients: [] })).toBe(fixture("pipeline_empty.d2"));
  });
  it("pd2_real_source_matches_cli", () => {
    const d: PipelineDesc = {
      sources: [{ uri: "gen:sine?f=1000", info: { kind: "generator", sample_rate: 48_000, center_hz: 0, channels: 1, complex: false }, stream_ids: [0], config: cfg(4096, "hann", 0.5), state: "running" }],
      clients: [],
    };
    expect(pipelineD2(d)).toBe(fixture("pipeline_sine.d2"));
  });
  it("pd2_complex_source_matches_cli", () => {
    const d: PipelineDesc = {
      sources: [
        { uri: "gen:qpsk?iq=1&fs=2400000&fc=100000000", info: { kind: "generator", sample_rate: 2.4e6, center_hz: 100e6, channels: 1, complex: true }, stream_ids: [0], config: cfg(1024, "blackman_harris", 0.75), state: "running" },
      ],
      clients: [],
    };
    expect(pipelineD2(d)).toBe(fixture("pipeline_qpsk.d2"));
  });
  it("pd2_escapes_labels_like_rust_q", () => {
    const d: PipelineDesc = {
      sources: [{ uri: 'a"b\\c$d\u0007', info: { kind: "file", sample_rate: 8000, center_hz: 0, channels: 2, complex: false }, stream_ids: [3, 4], config: cfg(256, { kaiser: { beta: 8.6 } }, 0), state: "eof" }],
      clients: [{ id: 7, kind: "web", peer: "127.0.0.1:5000", streams: [3], dropped: 2 }],
    };
    const t = pipelineD2(d);
    expect(t).toContain('src_0: "a\\"b\\\\c\\$d\\nfile · 8 kHz · real · 2 ch\\neof" {class: source_down}');
    expect(t).toContain("fft 256 · kaiser b=8.6 · 0% overlap");
    expect(t).toContain("st_3 -> cl_7 {class: wire_out}");
    expect(parseD2(t).nodes.find((n) => n.id === "src_0")!.label).toBe('a"b\\c$d\nfile · 8 kHz · real · 2 ch\neof');
  });
});

describe("cap:pipeline-d2 parse + layout", () => {
  it("pd2_parses_only_top_level_nodes_and_edges", () => {
    const g = parseD2(fixture("pipeline_qpsk.d2"));
    expect(g.nodes.map((n) => [n.id, n.cls])).toEqual([
      ["src_0", "source"],
      ["an_0", "analyzer"],
      ["st_0", "stream"],
      ["no_clients", "idle"],
    ]);
    expect(g.edges.map((e) => `${e.from}->${e.to}:${e.label}`)).toEqual(["src_0->an_0:blocks", "an_0->st_0:GLF1 frames"]);
    expect(g.nodes[0]!.label.split("\n")).toEqual(["gen:qpsk?iq=1&fs=2400000&fc=100000000", "generator · 2.4 MHz · complex IQ", "fc 100 MHz", "running"]);
  });

  it("pd2_layout_ranks_the_chain_left_to_right", () => {
    const d = localPipelineDesc({
      kind: "demo",
      streams: [
        { id: 1, label: "demo IQ", sampleRate: 250_000, centerHz: 433.92e6, complex: true },
        { id: 0, label: "demo audio", sampleRate: 48_000, centerHz: 0, complex: false },
      ],
      settings: DEFAULT_SETTINGS,
      paused: false,
      client: "web",
    });
    const text = pipelineD2(d);
    const L = layoutPipeline(parseD2(text));
    const rank = Object.fromEntries(L.nodes.map((n) => [n.id, n.rank]));
    expect(rank).toEqual({ src_0: 0, an_0: 1, st_0: 2, src_1: 0, an_1: 1, st_1: 2, cl_0: 3 });
    // Every edge runs left → right without overlapping boxes in a column.
    for (const e of L.edges) expect(e.points[0]![0]).toBeLessThan(e.points[3]![0]);
    for (const a of L.nodes)
      for (const b of L.nodes)
        if (a !== b && a.rank === b.rank) expect(a.y + a.h <= b.y || b.y + b.h <= a.y).toBe(true);
    expect(L.width).toBeGreaterThan(0);
    expect(text).toContain('src_0: "demo:demo audio\\ngenerator · 48 kHz · real · 1 ch\\nrunning"');
    expect(text).toContain("cl_0:");
    // Deterministic.
    expect(layoutPipeline(parseD2(text))).toEqual(L);
  });

  it("pd2_hostile_input_is_bounded", () => {
    expect(parseD2("a -> b\nb -> a\n").edges).toHaveLength(2);
    const L = layoutPipeline(parseD2("a -> b\nb -> c\nc -> a\n"));
    expect(L.nodes.every((n) => n.rank < 3)).toBe(true);
    const big = Array.from({ length: 5000 }, (_, i) => `n${i}: "x"`).join("\n");
    expect(parseD2(big).nodes.length).toBeLessThanOrEqual(2000);
    expect(parseD2('x: { y: "nested" }\nz: "top"').nodes.map((n) => n.id)).toEqual(["z"]);
  });
});
