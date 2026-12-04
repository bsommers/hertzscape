// cap:list-sources and cap:record (web): the source picker's entries in both modes, the attached
// `list_sources` round trip over the control channel, the .glfs recorder (GPUI layout) and the
// POST /api/record adapter's feature detection.
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it, vi } from "vitest";
import { keyToAction } from "../src/app/keymap";
import { menuToKey } from "../src/app/electron";
import { localSourceEntries, serverSourceEntries } from "../src/data/catalog";
import { GlfsRecorder, recordingName } from "../src/data/recorder";
import { fetchPipelineD2, httpBase, serverRecord } from "../src/data/serverApi";
import { startServer, type SourceStatus } from "../src/data/sources";
import { GridlineStore } from "../src/data/store";
import { DEFAULT_SETTINGS } from "../src/data/config";
import { decode, splitLengthPrefixed } from "../src/proto/decode";
import type { RecordingMsg, RecordMsg, SourceInfo } from "../src/proto/control";

const FRAMES = join(dirname(fileURLToPath(import.meta.url)), "../../tests/fixtures/frames");
const glf = (n: string) => new Uint8Array(readFileSync(join(FRAMES, n)));

const gen: SourceInfo = { id: "gen:sine?f=1000", kind: "generator", sample_rate: 48_000, center_hz: 0, channels: 1, complex: false, seekable: false, duration_s: null };
const iq: SourceInfo = { id: "gen:qpsk", kind: "generator", sample_rate: 2.4e6, center_hz: 100e6, channels: 1, complex: true, seekable: false };

describe("cap:list-sources", () => {
  it("ls01_standalone_lists_generators_mic_and_file", () => {
    const e = localSourceEntries();
    expect(e.map((x) => x.action.type)).toEqual(["demo", "demo", "demo", "mic", "file"]);
    expect(e.filter((x) => x.action.type === "demo").map((x) => (x.action as { set: string }).set)).toEqual(["both", "audio", "iq"]);
    expect(new Set(e.map((x) => x.key)).size).toBe(e.length);
  });

  it("ls02_server_items_become_open_entries", () => {
    const e = serverSourceEntries([gen, iq, gen, { ...gen, id: "" }]);
    expect(e.map((x) => x.action)).toEqual([
      { type: "open", uri: "gen:sine?f=1000" },
      { type: "open", uri: "gen:qpsk" },
    ]);
    expect(e[0]!.detail).toBe("generator · 48 kHz · real · 1 ch");
    expect(e[1]!.detail).toBe("generator · 2.4 MHz · complex IQ · fc 100 MHz");
  });

  it("ls03_attached_list_sources_round_trip_over_control_channel", async () => {
    const sent: string[] = [];
    class FakeWs {
      static OPEN = 1;
      readyState = 0;
      binaryType = "";
      onopen: (() => void) | null = null;
      onmessage: ((ev: { data: string | ArrayBuffer }) => void) | null = null;
      onclose: ((ev: { code: number }) => void) | null = null;
      onerror: (() => void) | null = null;
      constructor(readonly url: string) {
        sockets.push(this);
      }
      send(s: string) {
        sent.push(s);
      }
      close() {}
    }
    const sockets: FakeWs[] = [];
    vi.stubGlobal("WebSocket", FakeWs);
    const statuses: SourceStatus[] = [];
    const store = new GridlineStore();
    const h = startServer({ store, settings: DEFAULT_SETTINGS, deterministic: true, detTicks: 0, onStatus: (s) => statuses.push(s) }, "ws://127.0.0.1:7878/ws", "tok", null);
    const ws = sockets[0]!;
    await expect(h.listSources!()).rejects.toThrow(/not connected/);
    ws.readyState = 1;
    ws.onopen!();
    expect(JSON.parse(sent[0]!)).toEqual({ op: "hello", client: "web", version: "1", token: "tok" });
    const p1 = h.listSources!();
    const p2 = h.listSources!();
    expect(sent.filter((s) => JSON.parse(s).op === "list_sources")).toHaveLength(1);
    ws.onmessage!({ data: JSON.stringify({ op: "sources", items: [gen, iq] }) });
    expect((await p1).map((s) => s.id)).toEqual(["gen:sine?f=1000", "gen:qpsk"]);
    expect(await p2).toHaveLength(2);
    // Picking one opens it on the server.
    h.openUri!("gen:qpsk");
    expect(JSON.parse(sent.at(-1)!)).toEqual({ op: "open", uri: "gen:qpsk" });
    expect(h.conn).toEqual({ wsUrl: "ws://127.0.0.1:7878/ws", token: "tok" });
    h.stop();
    vi.unstubAllGlobals();
  });
});

describe("cap:record", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("rec01_r_key_and_menu_toggle_recording", () => {
    expect(keyToAction({ key: "r" })).toEqual({ type: "record" });
    expect(keyToAction({ key: "R" })).toEqual({ type: "record" });
    expect(keyToAction({ key: "r", targetTag: "INPUT" })).toBeNull();
    expect(keyToAction({ key: "r", ctrlKey: true })).toBeNull();
    expect(menuToKey("record")).toBe("r");
  });

  it("rec02_glfs_layout_is_u32le_length_plus_glf1_frame", () => {
    const r = new GlfsRecorder();
    const a = glf("power_db.glf");
    const b = glf("iq_points.glf");
    expect(r.push(a)).toBe(true);
    expect(r.push(b, 5)).toBe(true);
    expect(r.push(new Uint8Array(10))).toBe(false); // not a GLF1 frame
    expect(r.frames).toBe(2);
    const out = r.finish();
    expect(out.byteLength).toBe(8 + a.byteLength + b.byteLength);
    expect(new DataView(out.buffer).getUint32(0, true)).toBe(a.byteLength);
    const parts = splitLengthPrefixed(out);
    expect(parts).toHaveLength(2);
    expect([...parts[0]!]).toEqual([...a]);
    const d = decode(parts[1]!);
    expect(d.ok && d.frame.stream_id).toBe(5);
    expect(d.ok && d.frame.kind).toBe("iq_points");
    expect(recordingName(new Date("2026-01-02T03:04:05.678Z"))).toBe("hertzscape-2026-01-02T03-04-05.glfs");
  });

  it("rec03_size_cap_stops_recording", () => {
    const a = glf("power_db.glf");
    const r = new GlfsRecorder(2 * (a.byteLength + 4) + 1);
    expect([r.push(a), r.push(a), r.push(a)]).toEqual([true, true, false]);
    expect(r.full).toBe(true);
    expect(r.push(a)).toBe(false);
    expect(r.frames).toBe(2);
  });

  it("rec04_store_raw_tap_sees_ingested_frame_bytes", () => {
    const store = new GridlineStore();
    const r = new GlfsRecorder();
    store.rawTap = (b, id) => r.push(b, id);
    const bytes = glf("power_db.glf");
    const d = decode(bytes);
    if (!d.ok) throw new Error("fixture");
    store.ingest(d.frame, 1, 0, bytes);
    store.ingest(d.frame, 0, 0); // no raw bytes → not recorded
    expect(r.frames).toBe(1);
    const back = decode(splitLengthPrefixed(r.finish())[0]!);
    expect(back.ok && back.frame.stream_id).toBe(d.frame.stream_id + 1);
  });

  const recInfo = { stream_ids: [0], active: true, file: "rec-0001.wav", format: "wav" as const, samples: 0, seconds: 0, bytes: 0, max_s: 3600 };

  it("rec05_rest_record_adapter_matches_server_shape", async () => {
    const conn = { wsUrl: "ws://127.0.0.1:7878/ws", token: "tok" };
    expect(httpBase(conn.wsUrl)).toBe("http://127.0.0.1:7878");
    expect(httpBase("wss://h.example/ws")).toBe("https://h.example");
    const calls: { url: string; init?: RequestInit }[] = [];
    const respond = (status: number, body: unknown, type = "application/json") => async (url: string, init?: RequestInit) => {
      calls.push({ url, init });
      return new Response(typeof body === "string" ? body : JSON.stringify(body), { status, headers: { "content-type": type } });
    };
    expect(await serverRecord(conn, "start", 0, respond(405, ""))).toEqual({ supported: false });
    expect(await serverRecord(conn, "start", 0, respond(200, "<html>", "text/html"))).toEqual({ supported: false });
    expect(await serverRecord(conn, "start", 0, respond(403, { op: "error", code: "forbidden", message: "recording is disabled" }))).toEqual({ supported: true, ok: false, disabled: true, message: "recording is disabled" });
    expect(await serverRecord(conn, "stop", 3, respond(409, { op: "error", code: "not_recording", message: "stream 3 is not being recorded" }))).toEqual({ supported: true, ok: false, disabled: false, code: "not_recording", message: "stream 3 is not being recorded" });
    expect(await serverRecord(conn, "start", 1, respond(200, { op: "recording", recording: recInfo }))).toEqual({ supported: true, ok: true, recording: recInfo });
    const last = calls.at(-1)!;
    expect(last.url).toBe("http://127.0.0.1:7878/api/record");
    expect(last.init!.method).toBe("POST");
    expect((last.init!.headers as Record<string, string>).authorization).toBe("Bearer tok");
    expect(JSON.parse(String(last.init!.body))).toEqual({ stream_id: 1, action: "start" });
    expect(await serverRecord(conn, "stop", 0, async () => Promise.reject(new TypeError("network")))).toEqual({ supported: false });
  });

  it("rec06_control_channel_record_round_trip", async () => {
    const sent: string[] = [];
    const sockets: { readyState: number; onopen: () => void; onmessage: (ev: { data: string }) => void }[] = [];
    class FakeWs {
      static OPEN = 1;
      readyState = 1;
      binaryType = "";
      onopen: (() => void) | null = null;
      onmessage: ((ev: { data: string }) => void) | null = null;
      onclose = null;
      onerror = null;
      constructor() {
        sockets.push(this as never);
      }
      send(s: string) {
        sent.push(s);
      }
      close() {}
    }
    vi.stubGlobal("WebSocket", FakeWs);
    const h = startServer({ store: new GridlineStore(), settings: DEFAULT_SETTINGS, deterministic: true, detTicks: 0, onStatus: () => {} }, "ws://x/ws", null, null);
    const ws = sockets[0]!;
    const p = h.record!("start", 2);
    expect(JSON.parse(sent.at(-1)!)).toEqual({ op: "record", stream_id: 2, action: "start" });
    ws.onmessage({ data: JSON.stringify({ op: "recording", recording: recInfo }) });
    expect((await p).file).toBe("rec-0001.wav");
    const refused = h.record!("start", 2);
    ws.onmessage({ data: JSON.stringify({ op: "error", code: "forbidden", message: "recording is disabled" }) });
    await expect(refused).rejects.toMatchObject({ code: "forbidden" });
    // An unsolicited `recording` (stopped on its own) goes to the broadcast hook.
    const seen: string[] = [];
    h.onRecording = (r) => seen.push(`${r.file}:${r.active}:${r.message}`);
    ws.onmessage({ data: JSON.stringify({ op: "recording", recording: { ...recInfo, active: false, message: "max duration" } }) });
    expect(seen).toEqual(["rec-0001.wav:false:max duration"]);
    h.stop();
  });
});

describe("cap:pipeline-d2 REST", () => {
  it("pd2_fetch_sends_bearer_and_reports_errors", async () => {
    const seen: string[] = [];
    const ok = async (url: string, init?: RequestInit) => {
      seen.push(`${url} ${(init?.headers as Record<string, string>).authorization ?? ""}`);
      return new Response("direction: right\n", { status: 200 });
    };
    expect(await fetchPipelineD2({ wsUrl: "ws://h:1/ws", token: "t" }, ok)).toBe("direction: right\n");
    expect(seen).toEqual(["http://h:1/api/pipeline.d2 Bearer t"]);
    const denied = async () => new Response(JSON.stringify({ message: "missing or wrong token" }), { status: 401 });
    await expect(fetchPipelineD2({ wsUrl: "ws://h:1/ws", token: null }, denied)).rejects.toThrow("missing or wrong token");
  });
});

describe("cap:record control messages vs control.schema.json", () => {
  it("rec07_record_and_recording_messages_validate", async () => {
    const { Ajv } = await import("ajv");
    const schema = JSON.parse(readFileSync(join(dirname(fileURLToPath(import.meta.url)), "../../specs/001-neon-spectrum/contracts/control.schema.json"), "utf8"));
    const validate = new Ajv({ strict: false, validateFormats: false }).compile(schema);
    const rec: RecordMsg = { op: "record", stream_id: 0, action: "start" };
    const reply: RecordingMsg = { op: "recording", recording: { stream_ids: [0, 1], active: false, file: "a.cf32", format: "cf32", samples: 10, seconds: 0.1, bytes: 80, max_s: 60, message: "stopped" } };
    for (const m of [rec, { ...rec, action: "stop", format: "wav", max_s: 5 }, reply]) expect(validate(m), JSON.stringify(validate.errors)).toBe(true);
    expect(validate({ ...rec, stream_ids: [0] })).toBe(false); // unknown fields are rejected
  });
});
