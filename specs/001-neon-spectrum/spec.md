# Spec 001 — Hertzscape: neon spectrum analyzer

## What
A signal-analysis workbench that renders any signal as glowing Tron-style neon grids:
flowing 3D mesh terrains (power vs frequency vs time), 2D spectrum traces, waterfalls,
strip plots (time on X, frequency bands as vertical slices), oscilloscope (amplitude vs time),
and IQ constellations for software-defined radio. Several meshes can run at once, each bound to
a channel, band, or derived stream, and all move with the live signal.

## Inputs
- Live audio: microphone / system loopback (cpal natively, Web Audio in the browser).
- Files: WAV/FLAC (audio), CSV/TSV numeric columns, raw IQ (`cf32`, `cs16`, `cs8`, `cu8`), SigMF.
- Streams: stdin, TCP raw samples, WebSocket, `rtl_tcp` protocol (any RTL-SDR on the LAN).
- SDR hardware (feature-gated): SoapySDR (RTL-SDR, HackRF, Airspy, LimeSDR, PlutoSDR).
- Synthetic: built-in signal generator (tones, chirps, noise, AM/FM/FSK/QPSK), so every view
  works with no hardware and so tests are deterministic.

## Surfaces (one capability set, five front doors)
| Surface | Tech | Role |
|---|---|---|
| `hertzscape` CLI | Rust | analyze files headless → PNG/JSON/CSV, `serve`, `sources`, `record`, `pipeline --emit d2` |
| Web viewer | TS + React + three.js/R3F + **lumagrid** + WASM DSP | runs standalone in a browser *or* attached to the server |
| Rust client | Rust + **Iced** (sa-render via Iced's wgpu `shader` widget) | native, lowest latency |
| Electron app | Electron shell around the web viewer + `hertzscape serve` sidecar | desktop install, native dialogs, device access |
| GPUI app | Zed's GPUI | native desktop UI with GPUI panels; 3D drawn by the shared wgpu renderer into an image |

## Look ("realistic neon")
- Black-blue void, glowing cyan/magenta/amber lines, HDR bloom, light scanline + film grain,
  exponential distance fog so grids fade into the horizon, reflection of the mesh on a glossy floor grid.
- Mesh lines are anti-aliased in the fragment shader (barycentric/derivative wireframe), never GL lines.
- Color encodes power (shared palette "tron-ice" / "tron-ember" / "synthwave"); height encodes power.
- Motion: history scrolls toward the horizon with sub-frame interpolation; peaks emit "light cycle"
  trails; transients pulse the grid.

## Out of scope (v1)
Transmit, demodulation-to-audio beyond AM/FM preview, multi-user auth beyond a shared token,
mobile layouts, recording SDR at > 20 MS/s.

## Success criteria
1. `hertzscape analyze tone_1k.wav --png out.png` produces a golden-matching render (Δ ≤ 2% pixels).
2. All four GUI surfaces show the same live mic feed concurrently through one `hertzscape serve`.
3. 60 fps with 4 meshes × 2048 bins × 256 history rows on a mid-range iGPU; mic-to-pixel latency ≤ 50 ms.
4. An `rtl_tcp` stream at 2.4 MS/s displays a waterfall and a constellation without dropping frames
   for 10 minutes (dropped-block counter = 0 at steady state).
