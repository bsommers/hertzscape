# Implementation Plan: Hertzscape neon spectrum analyzer

## 1. Goal
Ship a Rust DSP core plus streaming server and four front-ends (web, native Rust, Electron, GPUI).
They share one wire format, one shader source and one theme, so any signal (audio, file, stream, SDR)
renders as live neon mesh, waterfall, strip, scope and constellation views on every surface.

## 2. Motivation (measured)
Greenfield project, so there are no measurements yet. The targets in `spec.md` §Success criteria are
the budgets. `tests/perf` measures them from Task 4 onward, and the targets stay provisional until
the first measurement (see sizing-limits-from-measurement).

## 3. Architecture
Diagram source: `diagrams/architecture.d2`; the rendered copy is `diagrams/architecture.svg`.
```
 Sources ──► sa-ingest ──Block──► sa-dsp ──SpectrumFrame──► sa-proto ──► sa-server (WS/REST)
 (audio,file,stdin,                (FFT/STFT/Welch/                     │        │
  tcp,rtl_tcp,soapy,gen)            bands/peaks/IQ)                      │        ├─► web viewer (TS, R3F, lumagrid)
                                       │                                 │        ├─► electron (web viewer + sidecar)
                                       └─► sa-wasm (same DSP in browser) │        ├─► sa-client (wgpu)
                                                                          └─► sa-render (wgpu, WGSL)◄─ sa-gpui
 shaders/*.wgsl ──naga──► generated GLSL ES 3.0 for three.js     theme/tron.json ──► Rust, lumagrid, GPUI
```

### Repo layout
```
Cargo.toml (workspace)
crates/sa-core     types, config, errors (no I/O)
crates/sa-dsp      windows, FFT, STFT, Welch, averaging, bands, peaks, IQ stats, decimation
crates/sa-ingest   Source trait + adapters (gen, wav, csv, iq, sigmf, stdin, tcp, rtl_tcp, cpal, soapy*)
crates/sa-proto    binary SpectrumFrame codec + control JSON (serde) + JSON Schema export
crates/sa-server   axum WS/REST hub, fan-out, backpressure, static web hosting
crates/sa-render   wgpu renderer: MeshView, Waterfall, Strip, Scope, Constellation; bloom; headless PNG
crates/sa-wasm     wasm-bindgen wrapper over sa-dsp
apps/cli           `hertzscape` binary
apps/client        Iced native client (sa-render drawn through iced's wgpu `shader` widget)
apps/gpui          GPUI desktop app
web/               Vite + React + three/R3F + lumagrid viewer (npm workspace)
electron/          Electron main/preload; loads web/ build; spawns `hertzscape serve`
shaders/           *.wgsl (single source) → build.rs/naga → web/src/gen/*.glsl
theme/tron.json    palette + glow tokens (single source)
docs/diagrams/     *.d2 → *.svg (rendered in verify)
scripts/verify.sh  tiered gate
```

## 4. Contracts (written before tasks; files in `contracts/`)
- `contracts/rust-api.rs`: `Block`, `Source`, `AnalyzerConfig`, `Analyzer`, `SpectrumFrame`,
  `ViewSpec`, `Renderer`, error enums. Authoritative.
- `contracts/wire-frame.md`: the binary frame layout `GLF1`, versioned and little-endian.
- `contracts/control.schema.json`: control-channel JSON (subscribe, configure, source select).
  Generated from `sa-proto` with `schemars`, and checked in CI so it does not drift.
- `contracts/theme.tron.json`: the palette/glow tokens consumed by all renderers and by lumagrid's `ThemeDefinition`.
- `contracts/surfaces.md`: the capability × surface matrix (designing-uniform-surfaces).

Key shapes, summarized:
```rust
pub enum Samples { Real { channels: u16, data: Vec<f32> /*interleaved*/ }, Complex(Vec<Complex32>) }
pub struct Block { pub seq: u64, pub t0_ns: u64, pub sample_rate: f64, pub center_hz: f64, pub samples: Samples }
pub trait Source: Send { fn info(&self) -> SourceInfo; fn read(&mut self, max: usize) -> Result<Option<Block>, SourceError>; }
pub struct AnalyzerConfig { fft_size: u32 /*pow2 64..=65536*/, window: Window, overlap: f32 /*0..=0.95*/,
  averaging: Averaging, db_ref: f32, bands: Option<BandSpec>, output_rate_hz: f32 /*1..=240*/ }
pub struct SpectrumFrame { seq, t_ns, stream_id: u16, kind: FrameKind, f_start_hz: f64, f_step_hz: f64, data: Vec<f32> }
pub enum FrameKind { PowerDb, BandsDb, Peaks, TimeSamples, IqPoints }
```

## 5. Global constraints
1. **One source of truth** for the DSP (`sa-dsp`, also compiled to WASM), the shaders (`shaders/*.wgsl`),
   the theme (`theme/tron.json`) and the wire format (`sa-proto`). No front-end re-implements FFT math
   or hand-writes GLSL. Generated files carry a `// GENERATED` header and are checked for drift.
2. **Wire format is versioned.** Decoders reject an unknown major version and ignore unknown trailing
   extension TLVs. Field order never changes inside a major version.
3. **Bounded everything.** Every untrusted length (file header, SigMF JSON, TCP frame, WS message,
   `rtl_tcp` stream) is capped before allocation: `fft_size ≤ 65536`, WS msg ≤ 1 MiB, SigMF meta ≤ 1 MiB,
   history ring ≤ 4096 rows, clients ≤ 32.
4. **Server binds 127.0.0.1 by default.** `--bind 0.0.0.0` requires `--token` or `--insecure-lan`.
5. **Never block the audio/ingest thread.** Slow consumers get dropped frames (counted), never backpressure on the source.
6. **Determinism.** The generator and all DSP are seedable and bit-stable across runs on one platform.
   Golden images are compared with tolerance, never byte-exact.
7. **Optional hardware.** SoapySDR and cpal sit behind cargo features (`sdr`, `audio`). The default build
   and the full test suite need no hardware, no SDR libraries and no network.
8. **Dependencies are pinned** in Cargo.lock / package-lock.json. lumagrid comes from `~/src/graphics/lumagrid`
   as a `file:` dependency until it is published; its `ChartPlugin` contract is consumed, never forked.
9. Builds/tests use `CARGO_TARGET_DIR=/datanapps/cargo-target/spectrum-analyzer` (never /tmp). Heavy builds may run on a
   remote Linux build host when one is available; the local machine is the fallback.
10. New helper scripts live in `scripts/` and are documented in `scripts/README.md`.

## 6. Pre-build exhaustive test matrix
Tiers: `smoke` `unit` `integration` `system` `perf` `stress` `torture` `security` `visual`.
`scripts/verify.sh [--quick|--full|--only <id>]` runs them. Quick = smoke+unit+security.

| ID | Dim | Scenario | Expected | Tier | Where |
|---|---|---|---|---|---|
| D-01 | happy | 1 kHz sine @48k, N=4096, Hann | peak bin = round(1000·N/fs) ±1; peak dB within 0.1 of coherent-gain-corrected | unit | sa-dsp/tests/fft.rs |
| D-02 | happy | two tones 1k/1.2k, Blackman-Harris | both resolved; valley ≥ 40 dB | unit | fft.rs |
| D-03 | boundary | fft_size 64 and 65536; 63, 0, 65537, non-pow2 | first two ok; rest `ConfigError::FftSize` | unit | config.rs |
| D-04 | boundary | overlap 0, 0.95, 0.96, NaN | ok, ok, error, error | unit | config.rs |
| D-05 | property | Parseval: Σ|x|² ≈ Σ|X|²/N for random x (proptest) | rel err < 1e-4 | unit | props.rs |
| D-06 | happy | complex IQ tone at +100 kHz, fs 2.4M, center 100M | peak at 100.1 MHz, spectrum fftshifted | unit | iq.rs |
| D-07 | boundary | DC-only, all-zero, single-sample impulse | finite dB (floor at db_floor), no NaN/Inf | unit | fft.rs |
| D-08 | negative | NaN/Inf samples in input | sanitized to 0, `sanitized_count` incremented | unit | fft.rs |
| D-09 | happy | band bins: octave & 1/3-octave & custom edges | band energy sums match bin sums ±1e-5 | unit | bands.rs |
| D-10 | happy | averaging exp/peak-hold/max-decay | follows closed-form expectation on step input | unit | avg.rs |
| D-11 | parity | same input through native sa-dsp and sa-wasm | max abs diff ≤ 1e-3 dB | integration | web/tests/parity.test.ts |
| I-01 | happy | gen source chirp 20–20k, 1 s | blocks contiguous: seq++, t0 monotonic | unit | sa-ingest/tests/gen.rs |
| I-02 | happy | WAV 16/24/32f, mono/stereo, FLAC | decoded to f32 [-1,1] | unit | wav.rs |
| I-03 | negative | truncated WAV, header claims 4 GiB data, bogus fmt chunk | `SourceError::Malformed`, alloc ≤ cap | security | fuzz + wav.rs |
| I-04 | happy | CSV with header, numeric cols, `--column`, `--rate` | samples match | unit | csv.rs |
| I-05 | negative | CSV ragged rows, non-numeric, 10 MB single line | typed error naming line; no OOM | security | csv.rs |
| I-06 | happy | raw cf32/cs16/cs8/cu8 round-trip | values equal after scale | unit | iq.rs |
| I-07 | negative | odd byte count / partial sample at EOF | partial tail dropped + counted | unit | iq.rs |
| I-08 | happy | SigMF meta+data, core:sample_rate, frequency | info populated | unit | sigmf.rs |
| I-09 | negative | SigMF meta > 1 MiB, wrong datatype, missing data file | typed errors | security | sigmf.rs |
| I-10 | happy | rtl_tcp fake server sends dongle header + cu8 | blocks; center/gain commands encoded right | integration | rtl_tcp.rs |
| I-11 | fault | rtl_tcp server closes mid-stream / stalls 5 s | `Disconnected`/`Timeout`, reconnect with backoff, no panic | torture | rtl_tcp.rs |
| I-12 | happy | stdin pipe `ffmpeg … -f f32le -` | consumed | system | tests/system/stdin.sh |
| P-01 | happy | encode/decode every FrameKind | round-trip identical | unit | sa-proto/tests |
| P-02 | negative | bad magic, major ver 2, bins=u32::MAX, length mismatch | `DecodeError::*`, no alloc beyond cap | security | + cargo-fuzz target `frame_decode` |
| P-03 | compat | unknown trailing TLV | ignored | unit | sa-proto |
| P-04 | contract | generated control.schema.json == checked-in | no diff | smoke | verify.sh |
| P-05 | contract | TS decoder (web) decodes Rust-encoded golden frames | identical numbers | integration | web/tests/proto.test.ts |
| S-01 | happy | serve gen source; WS client subscribes stream 0 | frames at output_rate ±10% | integration | sa-server/tests |
| S-02 | concurrency | 32 clients, one slow (no read) | others unaffected; slow client gets drops counted then evicted after 5 s | stress | server_stress.rs |
| S-03 | security | bind 0.0.0.0 without token | refuses to start, exit code 2 | security | cli tests |
| S-04 | security | WS without/with wrong token; msg > 1 MiB; 33rd client | 401 / close 1009 / 503 | security | server_sec.rs |
| S-05 | idempotency | duplicate `subscribe`, `configure` with same config | no duplicate streams | integration | sa-server/tests |
| S-06 | fault | source errors mid-stream | clients receive `status{state:"error"}`, server stays up | torture | server_faults.rs |
| R-01 | visual | headless render of golden frame set per view (mesh, waterfall, strip, scope, constellation) | ≤ 2% pixel diff vs golden PNG | visual | sa-render/tests/golden.rs |
| R-02 | boundary | bins 1, 2, 65536; history 1, 4096; empty frame | renders, no wgpu validation errors | unit | sa-render |
| R-03 | contract | naga WGSL→GLSL generated files up to date & compile in headless Chromium | no diff; no shader errors | smoke/integration | verify.sh + playwright |
| R-04 | perf | 4 meshes × 2048 × 256 rows | p95 frame ≤ 16.7 ms (headless, timestamp queries) | perf | benches/render.rs |
| W-01 | system | web viewer standalone: drop WAV → mesh + waterfall visible | Playwright screenshot matches ±3% | visual | web/e2e/file.spec.ts |
| W-02 | system | web attached to `hertzscape serve --source gen` | live frames, seq increasing, fps ≥ 50 | system | web/e2e/live.spec.ts |
| W-03 | contract | lumagrid conformance kit on `neonMeshPlugin`, `waterfallPlugin`, `stripPlugin` | 8/8 checks pass | unit | web/src/plugins/*.test.tsx |
| W-04 | a11y | keyboard: cycle views, pause, zoom; each canvas has accessible name | pass | system | web/e2e/a11y.spec.ts |
| E-01 | system | electron launches, sidecar starts, auto-attaches, quits sidecar on exit | no orphan process | system | electron/tests/launch.spec.ts |
| E-02 | security | contextIsolation on, nodeIntegration off, CSP set, only allow-listed IPC | asserted | security | electron/tests |
| C-01 | system | Iced native client `--connect ws://…` and `--source gen` | renders 300 frames, exits 0 (`--frames 300 --headless-check`) | system | apps/client/tests |
| G-01 | system | gpui app opens, receives frames, image-texture path updates ≥ 30 fps | pass | system | apps/gpui/tests (macOS/Linux) |
| X-01 | uniform | each capability in `surfaces.md` has a test on each surface that claims it | matrix test generates from surfaces.md | smoke | scripts/check_surfaces.py |
| X-02 | docs | every `docs/diagrams/*.d2` renders with `d2` | exit 0 | smoke | verify.sh |
| T-01 | stress | 10 min rtl_tcp replay at 2.4 MS/s (recorded fixture) | dropped_blocks = 0 after warmup; RSS stable ±5% | stress | tests/stress/sdr_soak.sh |

## 7. Tasks (dependency-ordered; each ends green and committable)
Waves show what can run in parallel. Each task: write the matrix tests first (failing), implement, and
wire into `scripts/verify.sh`.

**Wave 0**
- **T0 Scaffold.** Cargo workspace, npm workspaces (web, electron), `scripts/verify.sh` with tiers,
  `theme/tron.json`, `contracts/` copied in, `docs/diagrams/*.d2`, CI-free local gate. Verify: `scripts/verify.sh --quick` → 0 tests, exit 0.

**Wave 1 (parallel after T0)**
- **T1 sa-core + sa-dsp.** Produces `AnalyzerConfig`, `Analyzer::push(Block) -> Vec<SpectrumFrame>`. Tests D-01..D-10.
- **T2 sa-proto.** Produces the `GLF1` codec, the control messages, the schema export, and a fuzz target. Tests P-01..P-04.
- **T3 shaders + theme pipeline.** `shaders/*.wgsl` (grid floor, mesh wireframe w/ derivative AA, waterfall,
  bloom threshold/blur/composite, scanline+grain), naga build step → `web/src/gen/*.glsl`. Test R-03 (diff part).

**Wave 2**
- **T4 sa-ingest** (needs T1 types). gen, wav/flac (symphonia), csv, iq, sigmf, stdin, tcp, rtl_tcp; `audio` feature (cpal); `sdr` feature (soapysdr). Tests I-01..I-11.
- **T5 sa-render** (needs T1, T3). wgpu views + headless PNG. Tests R-01, R-02, R-04.
- **T6 sa-wasm + web proto/decoder** (needs T1, T2). Tests D-11, P-05.

**Wave 3**
- **T7 sa-server + `hertzscape` CLI** (needs T2, T4). `serve`, `analyze`, `sources`, `record`, `pipeline --emit d2`. Tests S-01..S-06, I-12.
- **T8 Web viewer** (needs T3, T6). Views as lumagrid `ChartPlugin`s (`neonMesh`, `waterfall`, `strip`,
  `scope`, `constellation`, `peakTable`, `bandHeatmap` via native lumagrid heatmap); `tron` ThemeDefinition from tron.json;
  postprocessing bloom; standalone (WASM + Web Audio + file drop) and attached modes. Tests W-01, W-03, W-04.

**Wave 4**
- **T9 Rust native client — Iced** (needs T5, T7). Iced app: controls/panels as Iced widgets styled from tron.json; 3D/2D views drawn by sa-render inside `iced::widget::shader` (shares Iced's wgpu device, so no image copies). Test C-01.
- **T10 Electron** (needs T7, T8). Tests E-01, E-02.
- **T11 GPUI app** (needs T5, T7). Test G-01. Risk: GPUI cannot host a wgpu surface, so sa-render
  draws offscreen and hands GPUI an RGBA image each frame. Fallback if that is too slow: lower the 3D pane resolution to 50%.
- **T12 Live integration** (needs T7, T8). W-02, X-01, T-01 soak with recorded rtl_tcp fixture, R-04 perf report.

## 8. Threat & failure model
| Threat / edge | L | I | Mitigation |
|---|---|---|---|
| Malicious file header lengths (WAV/SigMF/IQ) | M | H | cap before alloc; cargo-fuzz targets; I-03/I-09 |
| Untrusted network rtl_tcp/WS peers | M | H | frame/length caps, timeouts, token on non-loopback, client cap |
| Slow client starves server | H | M | per-client bounded queue, drop-oldest, evict; S-02 |
| Audio callback blocked by DSP | M | H | lock-free SPSC ring between callback and DSP thread |
| GPU absent / headless CI | H | M | wgpu falls back to software rasterizer (lavapipe/WARP); visual tests use it |
| Shader drift between WGSL and GLSL | M | M | single WGSL source + generated GLSL + diff check R-03 |
| GPUI API churn (pre-1.0, git dep) | H | M | pin rev; keep GPUI app thin over sa-render |
| Electron RCE via renderer | L | H | contextIsolation, no nodeIntegration, CSP, narrow preload API; E-02 |
| SDR libs missing | H | L | `sdr` feature off by default; rtl_tcp covers SDR with zero native deps |
| Float edge cases (NaN, log 0) | M | M | sanitize + db floor; D-07/D-08 |

## 9. Verification plan
```bash
scripts/verify.sh --quick     # smoke+unit+security; expected: all pass, ~60 tests
scripts/verify.sh             # + integration, system, visual (headless wgpu + Playwright Chromium)
scripts/verify.sh --full      # + perf, stress (10 min soak), fuzz 60 s per target
```
Each tier prints `TIER <name>: <passed>/<total>`. The gate fails on any failure, on generated-file drift
(schema, GLSL), or on a d2 render error.

## Adversarial review notes (folded in)
- The WASM parity test D-11 needs sa-dsp to avoid platform SIMD that changes results, so `rustfft`
  runs in scalar mode for the parity build and tolerances are in dB, not bits.
- Decimating bins for display must use max-hold per output bin, not averaging; averaging hides narrow carriers.
- Frame timestamps come from the source clock, not wall clock, so file playback at 10× speed still scrolls correctly.
- Electron sidecar ports: pick an ephemeral port and pass it via argv/IPC. Never hardcode 8080.

## 10. Precision roadmap (added 2026-12-03; f32 accepted for v1.0)
**Measured gap:** Peaks frames carry `[hz, db]` as f32. A 24-bit mantissa at ~100 MHz gives a step of ~8 Hz
(T1 report). PowerDb bins are not affected: bin frequency = `f_start_hz + i·f_step_hz`, and both are f64 in the header.
Resolution has two separate limits, with one task each:

**T13: f64 precision on the wire and in the math (additive, wire v1.1)** (needs T7 merged, because it touches sa-core types used everywhere)
- sa-core: `SpectrumFrame` gains `peak_hz_f64: Option<Vec<f64>>`. Constructors move to `SpectrumFrame::new(..)` + builder
  so the next added field does not break every struct literal (do this refactor first, in the same task).
- sa-proto: TLV `4` = f64[] exact peak frequencies (same order as data pairs). `ver_minor` = 1.
  v1.0 decoders skip it (unknown TLV rule), and the f32 `data` stays filled, so old clients keep working.
- sa-dsp: every frequency computation (bin centers, parabolic interpolation, band edges, center ± fs/2) runs in f64;
  power and dB stay f32 (dB precision is not the limit).
- Web/TS decoder + Iced/GPUI readouts prefer TLV 4 when present.
- Tests: PR-01 peak at 100.000_001_5 MHz (fs 2.4 MHz, N=65536, zoom off) reported within interpolation error
  (< 0.5 Hz at good SNR) via TLV 4; PR-02 a v1.0 decoder (golden fixture decoder pinned) decodes a v1.1 frame;
  PR-03 a v1.1 decoder on a v1.0 frame falls back to f32 data; PR-04 fixtures regenerated + `check_generated.sh` green.

**T14: Zoom FFT (frequency resolution, not number format)** (needs T13)
- `AnalyzerConfig.zoom: Option<Zoom { center_hz: f64, span_hz: f64 }>` (serde default None, so it is backward compatible).
- Pipeline: f64 NCO mix to the zoom center → polyphase/CIC + FIR decimation by `floor(fs/span)` → FFT. Resolution
  becomes span/N instead of fs/N (e.g. 2.4 MS/s, span 10 kHz, N 4096 → 2.4 Hz bins vs 586 Hz).
- NCO phase accumulates in f64 (or a u64 fixed-point phase) to avoid drift over long runs.
- Views: the mesh/waterfall keep their texture contract, and only `f_start_hz`/`f_step_hz` change.
- Tests: Z-01 two tones 5 Hz apart resolved at span 1 kHz; Z-02 NCO phase drift < 1e-6 rad after 1e9 samples;
  Z-03 alias rejection ≥ 70 dB at the decimated band edge; Z-04 boundaries (span > fs → ConfigError, span ≤ 0).
- As-built: `sa_dsp::zoom`. u64 fixed-point NCO (exact phase accumulation), then a complex64 rotator re-seeded
  every 256 samples. Decimation is multistage polyphase FIR (Kaiser, 85 dB): k × (/2) plus a final /m (m ≤ 64).
  CIC was rejected because its integrators need wrapping integer arithmetic, and the raw-unit real sources
  are unbounded. D' = floor(fs/span) when it is ≤ 64 or equals m·2^k; otherwise it is rounded down to that
  form (at most 3% smaller, so the band never gets narrower than the span). The final stage is flat to
  ±0.4·fs_out and stops at ±0.5·fs_out, so the outer 10% on each side of the display is transition band.
  Real input is mixed with gain 2, which keeps a full-scale sine at 0 dBFS. Frames: complex_source and
  fftshifted are true, f_start = center − fs_out/2, f_step = fs_out/N. Changing the zoom drops buffered
  samples. Measured: Z-02 1.2e-10 rad, Z-03 ≥ 84.9 dB (/48 single stage and /480 multistage), Z-01 dip 47 dB.
  Speed: 25–72 M input samples/s on one core.
  `ConfigError::Zoom`, `AnalyzerConfig::validate_for_source`, and `Zoom::{parse, stepped}` are shared by the CLI,
  GPUI and Iced; `limits::MAX_ZOOM_DECIMATION` = 2^24. Surfaces: CLI/GPUI `--zoom C:S`, `configure.zoom`,
  a web Zoom input, and native `z`/`Z` keys.

Optional later (no task yet): f64 `data` frame kind for scientific export (CLI `analyze --json --f64`) if a user needs
dB beyond f32 (~1e-7 relative). The display path never needs it.

### Follow-up from T6 (D-11 parity): RESOLVED 2026-12-03 via `sa_dsp::FftBackend::Scalar`
Native sa-dsp uses rustfft SIMD (AVX) and wasm uses the scalar path. Bins 60+ dB below the peak differ by up to 0.04 dB
at low noise, so the parity fixtures were given noise_amp 0.2 to keep every bin within ~75 dB of the peak.
That narrows D-11. T12 adds D-11b: tolerance that grows with depth below the peak (≤1e-3 dB within 40 dB,
≤0.05 dB to 80 dB, unchecked below db_floor+20) on a low-noise signal, or a `scalar` feature on sa-dsp to force parity.

Resolution: sa-dsp has a runtime `FftBackend { Auto, Scalar }` (`Analyzer::set_fft_backend`, kept across reconfigure).
It is a runtime switch, not a cargo feature, so workspace feature unification cannot silently re-enable SIMD.
sa-wasm forces Scalar, so the native fixtures are generated on the same rustfft path the browser runs. Fixtures now use
noise_amp 1e-4 (frames span 137–141 dB). Measured max |diff| is 1.9e-5 dB (tolerance 1e-3), and `d11_cases_cover_deep_bins`
keeps the cases deep (> 80 dB). The servers and native apps keep `Auto` (SIMD) for speed.
