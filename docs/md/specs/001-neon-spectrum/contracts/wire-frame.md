# Wire frame `GLF1` (binary, little-endian, one per WebSocket binary message)

| off | size | field | notes |
|---|---|---|---|
| 0 | 4 | magic | ASCII `GLF1` |
| 4 | 1 | ver_major | 1. Decoders reject != 1 |
| 5 | 1 | ver_minor | additive changes only. Encoders write 1 (v1.1); decoders accept any value |
| 6 | 1 | kind | FrameKind (1..=5); unknown → `DecodeError::Kind` |
| 7 | 1 | flags | bit0 = complex source, bit1 = fftshifted, bit2 = has TLVs |
| 8 | 2 | stream_id | u16 |
| 10 | 2 | reserved | 0 |
| 12 | 8 | seq | u64 |
| 20 | 8 | t_ns | u64 source clock |
| 28 | 8 | f_start_hz | f64 |
| 36 | 8 | f_step_hz | f64 |
| 44 | 4 | n | u32 count of f32 values; MUST be ≤ 262144 |
| 48 | 4n | data | f32[n] |
| 48+4n | … | TLVs | `u16 type, u16 len, bytes`; unknown types skipped; total msg ≤ 1 MiB |

Defined TLVs: `1` band edges (f64[]), `2` source stats JSON (UTF-8, ≤ 4 KiB), `3` overload flag,
`4` (v1.1) exact peak frequencies f64[] (one per Peaks data pair). Decoders that predate TLV 4 skip it.
Decoding errors: `Short`, `Magic`, `Version{major}`, `Kind(u8)`, `TooLarge{n}`, `LengthMismatch`, `BadTlv`.
The TS decoder (`web/src/proto/decode.ts`) must produce identical results on `tests/fixtures/frames/*.glf`.

# Control channel (WebSocket text messages, JSON; schema: control.schema.json)
Client → server:
- `{"op":"hello","token":"…","client":"web|client|gpui|electron|cli","version":"1"}`
- `{"op":"list_sources"}` · `{"op":"open","uri":"gen:sine?f=1000"}` → `{"op":"opened","source":SourceInfo,"stream_ids":[0,1]}`
- `{"op":"configure","stream_id":0,"config":AnalyzerConfig}` (idempotent)
- `{"op":"subscribe","stream_ids":[0],"kinds":["power_db","bands_db"],"max_bins":2048}` (server decimates with max-hold)
- `{"op":"pause"|"resume"|"seek","t_s":12.5}`
- `{"op":"record","stream_id":0,"action":"start"|"stop","format":"wav"|"cf32","max_s":10}` → `{"op":"recording","recording":RecordingInfo}` (G1)
Server → client: `{"op":"status","state":"running|paused|eof|error","message":…,"stats":{…}}`, `{"op":"error","code":"…","message":…}`,
`{"op":"recording","recording":RecordingInfo}` (reply to `record`; also broadcast when a recording stops on its own).
REST mirror: `GET /api/sources`, `POST /api/open`, `POST /api/configure`, `GET /api/status`, `GET /api/schema`,
`GET /api/snapshot?stream=N`, `GET /api/pipeline.d2`, `POST /api/record`, `GET /api/record`.

## As-built: server-side raw recording (G1, 2026-12-04)
- `POST /api/record` body = the `record` message without `op` (`{"stream_id":0,"action":"start"}`; `format`, `max_s`
  optional; unknown fields such as `path`/`file` are rejected with 4xx). Reply: `{"op":"recording","recording":RecordingInfo}`.
  `GET /api/record` → `{"recordings":[RecordingInfo…]}` (active or last finished, one per source); `/api/status` sources
  carry `recording` too.
- `RecordingInfo` = `{stream_ids, active, file, format, samples, seconds, bytes, max_s, message?}`. `file` is a bare
  name inside the server's record dir, never a path. `samples` counts sample frames per channel. `message` (once
  stopped): `stopped`, `max duration`, `max size`, `end of stream`, `source stopped`, `write error: …`.
- What is recorded: the raw input samples of the source behind `stream_id`, all of its channels (`wav` = 32-bit float,
  one channel per source channel, I/Q as two channels; `cf32` = interleaved LE f32 I/Q, real mono only). Default
  format: `wav` for real sources, `cf32` for complex. Writer: `sa_ingest::record::SampleWriter` (shared with
  `hertzscape record` and the Iced client's local `r`).
- `start` is idempotent (an active recording is returned as is); `stop` of a finished recording returns its final
  state; `stop` with none ever → 409 `not_recording`. Unknown stream → 404 `unknown_stream`.
- Security: off unless `hertzscape serve --record-dir DIR` (canonicalized at start; 403 `forbidden` otherwise) and
  always off on an unauthenticated LAN bind (`--insecure-lan` without token). File names are generated
  (`hertzscape-s<stream>-<unix_ms>[-k].<ext>`), created with `create_new` (no overwrite, no symlink follow), mode 0600.
  No client-supplied path or name exists in the API. Caps: `max_s` clamped to `--record-max-s` (default 600 s),
  payload ≤ `--record-max-mib` (default 1024 MiB; WAV also ≤ 4 GiB), ≤ 4 concurrent recordings (one per source).
  The route sits behind the same bearer-token middleware as every `/api` route; WS `record` requires `hello` auth.


## As-built clarifications (T2, 2026-12-03)
- Effective max values per frame = 262132 (48-byte header + 4n must fit the 1 MiB message cap); `MAX_FRAME_VALUES` (262144) is the pre-check, the byte cap is final.
- TLV 3 (overload) payload is exactly 1 byte. A repeated known TLV is `BadTlv`. Unknown TLVs and unknown flag bits are ignored.
- `TooLarge{n}` carries a u64 (value count or byte length).
- Stats TLV is exposed via `decode_ext` → `Decoded { frame, stats_json }` and `encode_with_stats`.
- Control: `list_sources`, `pause`, `resume` serialize as `{"op":"pause"}` (empty struct variants); unknown fields are rejected. Optional: `token`, `max_bins`, `message`, `stats`.
- Golden fixtures: `tests/fixtures/frames/*.glf` + `.json` sidecars (`seq`/`t_ns` as decimal strings for JS safety).

## As-built: wire v1.1 (T13, 2026-12-04)
- `ver_minor` = 1. The only addition is TLV 4; a v1.0 decoder skips it (unknown TLV rule) and still reads the f32
  `[hz, db]` pairs in `data`, which v1.1 encoders keep filled (f32-rounded hz).
- TLV 4 payload: `f64[len/8]` little-endian, one exact frequency per Peaks data pair, same order. Validation (strict,
  like TLVs 1–3): kind must be Peaks, `len == 8 * (n / 2)`, at most once; otherwise `BadTlv`. Encoders refuse a
  mismatched `peak_hz_f64` with `EncodeError::BadPeakHz { got, expected }`.
- Size: bounded by the u16 TLV length (≤ 8191 peaks) and by `n` (the count must equal n/2), so the decoder never
  allocates more than the input. sa-dsp emits ≤ `limits::MAX_PEAKS` (32) peaks = 256 bytes. `sa_core::limits` is
  unchanged: no new cap is needed because TLV 4 can never exceed the existing per-TLV u16 and 1 MiB message caps.
- Consumers prefer TLV 4: Rust `SpectrumFrame::peak_hz(i)`, TS `peakHz(frame, i)` (web/src/proto/decode.ts); both fall
  back to the f32 value for v1.0 frames. Used by the web store, Iced and GPUI peak readouts and `hertzscape analyze`.
- Fixtures: every golden frame is now encoded as v1.1 (byte 5 = 1); `peaks_f64` carries TLV 4 with frequencies f32
  cannot represent; `peaks_v1_0` is byte-for-byte a v1.0 frame (byte 5 = 0, no TLV 4). Sidecars gained `ver_minor`
  and `peak_hz_f64`, and their keys are explicitly sorted (independent of `serde_json/preserve_order` unification).
- Pinned v1.0 decoders for PR-02: `crates/sa-proto/tests/support/v1_0_decoder.rs`, `web/tests/support/decode_v1_0.ts`.
