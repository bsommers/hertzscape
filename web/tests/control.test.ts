// Control message TS types vs specs/001-neon-spectrum/contracts/control.schema.json.
// The samples are typed with the hand-written TS types (checked by `npm run typecheck`) and
// validated against the generated JSON schema with ajv, so the two cannot drift silently.
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { Ajv } from "ajv";
import { describe, expect, it } from "vitest";
import {
  DEFAULT_ANALYZER_CONFIG,
  encodeClientMsg,
  parseServerMsg,
  type AnalyzerConfig,
  type ClientMsg,
  type ServerMsg,
  type SourceInfo,
} from "../src/proto/control";

const SCHEMA_PATH = join(
  dirname(fileURLToPath(import.meta.url)),
  "../../specs/001-neon-spectrum/contracts/control.schema.json",
);
const schema = JSON.parse(readFileSync(SCHEMA_PATH, "utf8")) as {
  definitions: Record<string, { properties?: Record<string, { default?: unknown }> }>;
};
// Formats like "uint32"/"float" are schemars annotations, not validation formats.
const ajv = new Ajv({ strict: false, validateFormats: false, allErrors: true });
const validate = ajv.compile(schema);
const validateDef = (name: string) =>
  ajv.compile({ $ref: `ctl#/definitions/${name}` });
ajv.addSchema(schema, "ctl");

function check(msg: unknown): boolean {
  const okv = validate(msg);
  if (!okv) console.error(JSON.stringify(msg), ajv.errorsText(validate.errors));
  return okv;
}

const source: SourceInfo = {
  id: "gen0",
  kind: "generator",
  sample_rate: 48000,
  center_hz: 0,
  channels: 2,
  complex: false,
  seekable: false,
  duration_s: null,
};

const fullConfig: AnalyzerConfig = {
  fft_size: 2048,
  window: { kaiser: { beta: 8.6 } },
  overlap: 0.75,
  averaging: { mode: "max_decay", db_per_s: 20 },
  db_ref: 0,
  db_floor: -140,
  bands: { kind: "edges", hz: [20, 200, 2000, 20000] },
  peaks: 4,
  output_rate_hz: 30,
  emit_time: false,
  emit_iq: true,
  zoom: { center_hz: 1000, span_hz: 100 },
};

const clientMsgs: ClientMsg[] = [
  { op: "hello", client: "web", version: "1" },
  { op: "hello", client: "electron", version: "1", token: "s3cret" },
  { op: "hello", client: "cli", version: "1", token: null },
  { op: "list_sources" },
  { op: "open", uri: "gen:sine?f=1000" },
  { op: "configure", stream_id: 0, config: fullConfig },
  { op: "configure", stream_id: 1, config: { fft_size: 1024, window: "blackman_harris" } },
  { op: "configure", stream_id: 1, config: { averaging: { mode: "none" }, bands: { kind: "third_octave" } } },
  { op: "configure", stream_id: 1, config: { averaging: { mode: "peak_hold" }, bands: { kind: "linear", count: 32 } } },
  { op: "configure", stream_id: 1, config: { averaging: { mode: "exponential", alpha: 0.5 }, bands: null } },
  // cap:zoom — zoom rides in `configure` (T14); null = full band
  { op: "configure", stream_id: 1, config: { zoom: { center_hz: 100.1e6, span_hz: 10e3 } } },
  { op: "configure", stream_id: 1, config: { zoom: null } },
  { op: "subscribe", stream_ids: [0, 1], kinds: ["power_db", "bands_db"], max_bins: 2048 },
  { op: "subscribe", stream_ids: [0], kinds: ["peaks", "time_samples", "iq_points"] },
  { op: "pause" },
  { op: "resume" },
  { op: "seek", t_s: 12.5 },
];

const serverMsgs: ServerMsg[] = [
  { op: "hello_ok", server_version: "0.1.0" },
  { op: "sources", items: [source, { ...source, id: "rtl", kind: "rtl_tcp", complex: true, channels: 1 }] },
  { op: "opened", source, stream_ids: [0, 1] },
  { op: "status", state: "running" },
  { op: "status", state: "eof", message: "end of file", stats: { frames_out: 10, sanitized_samples: 0, dropped_blocks: 2 } },
  { op: "status", state: "paused", message: null, stats: null },
  { op: "error", code: "unauthorized", message: "bad token" },
];

describe("control messages vs control.schema.json", () => {
  it.each(clientMsgs.map((m) => [m.op, m] as const))("client %s is valid", (_op, m) => {
    expect(check(m)).toBe(true);
    expect(check(JSON.parse(encodeClientMsg(m)))).toBe(true);
  });

  it.each(serverMsgs.map((m) => [m.op, m] as const))("server %s is valid", (_op, m) => {
    expect(check(m)).toBe(true);
    expect(parseServerMsg(JSON.stringify(m))).toEqual(m);
  });

  it("rejects invalid messages", () => {
    const bad: unknown[] = [
      { op: "hello", client: "web" }, // missing version
      { op: "hello", client: "browser", version: "1" }, // unknown client kind
      { op: "pause", extra: 1 }, // unknown field
      { op: "open" },
      { op: "subscribe", stream_ids: [0], kinds: ["spectrogram"] },
      { op: "configure", stream_id: 0, config: { window: "triangle" } },
      { op: "configure", stream_id: 0, config: { averaging: { mode: "exponential" } } },
      { op: "status", state: "stopped" },
      { op: "nope" },
    ];
    for (const m of bad) expect(validate(m)).toBe(false);
  });

  it("DEFAULT_ANALYZER_CONFIG matches the schema defaults and validates", () => {
    const props = schema.definitions.AnalyzerConfig?.properties ?? {};
    expect(Object.keys(props).sort()).toEqual(Object.keys(DEFAULT_ANALYZER_CONFIG).sort());
    const f32 = (v: unknown): unknown =>
      typeof v === "number" ? Math.fround(v) : v && typeof v === "object"
        ? Object.fromEntries(Object.entries(v).map(([k, x]) => [k, f32(x)]))
        : v;
    for (const [k, p] of Object.entries(props)) {
      expect(f32(p.default), k).toEqual(f32(DEFAULT_ANALYZER_CONFIG[k as keyof AnalyzerConfig]));
    }
    expect(validateDef("AnalyzerConfig")(DEFAULT_ANALYZER_CONFIG)).toBe(true);
  });

  it("parseServerMsg rejects garbage", () => {
    expect(parseServerMsg("not json")).toBeNull();
    expect(parseServerMsg("[]")).toBeNull();
    expect(parseServerMsg('{"op":"hello"}')).toBeNull(); // client op
    expect(parseServerMsg("x".repeat((1 << 20) + 1))).toBeNull();
  });
});
