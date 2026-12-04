# Wire frame `GLF1` (binary, little-endian, one per WebSocket binary message)

| off | size | field | notes |
|---|---|---|---|
| 0 | 4 | magic | ASCII `GLF1` |
| 4 | 1 | ver_major | 1. Decoders reject != 1 |
| 5 | 1 | ver_minor | additive changes only |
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

Defined TLVs: `1` band edges (f64[]), `2` source stats JSON (UTF-8, ≤ 4 KiB), `3` overload flag.
Reserved (v1.1, task T13): `4` exact peak frequencies f64[] (one per Peaks data pair). Decoders that predate it skip it.
Decoding errors: `Short`, `Magic`, `Version{major}`, `Kind(u8)`, `TooLarge{n}`, `LengthMismatch`, `BadTlv`.
The TS decoder (`web/src/proto/decode.ts`) must produce identical results on `tests/fixtures/frames/*.glf`.

# Control channel (WebSocket text messages, JSON; schema: control.schema.json)
Client → server:
- `{"op":"hello","token":"…","client":"web|client|gpui|electron|cli","version":"1"}`
- `{"op":"list_sources"}` · `{"op":"open","uri":"gen:sine?f=1000"}` → `{"op":"opened","source":SourceInfo,"stream_ids":[0,1]}`
- `{"op":"configure","stream_id":0,"config":AnalyzerConfig}` (idempotent)
- `{"op":"subscribe","stream_ids":[0],"kinds":["power_db","bands_db"],"max_bins":2048}` (server decimates with max-hold)
- `{"op":"pause"|"resume"|"seek","t_s":12.5}`
Server → client: `{"op":"status","state":"running|paused|eof|error","message":…,"stats":{…}}`, `{"op":"error","code":"…","message":…}`.
REST mirror: `GET /api/sources`, `POST /api/open`, `POST /api/configure`, `GET /api/status`, `GET /api/schema`.

## As-built clarifications (T2, 2026-12-03)
- Effective max values per frame = 262132 (48-byte header + 4n must fit the 1 MiB message cap); `MAX_FRAME_VALUES` (262144) is the pre-check, the byte cap is final.
- TLV 3 (overload) payload is exactly 1 byte. A repeated known TLV is `BadTlv`. Unknown TLVs and unknown flag bits are ignored.
- `TooLarge{n}` carries a u64 (value count or byte length).
- Stats TLV is exposed via `decode_ext` → `Decoded { frame, stats_json }` and `encode_with_stats`.
- Control: `list_sources`, `pause`, `resume` serialize as `{"op":"pause"}` (empty struct variants); unknown fields are rejected. Optional: `token`, `max_bins`, `message`, `stats`.
- Golden fixtures: `tests/fixtures/frames/*.glf` + `.json` sidecars (`seq`/`t_ns` as decimal strings for JS safety).
