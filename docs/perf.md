# Performance

Measured results for the performance and stress rows of the test matrix
(`specs/001-neon-spectrum/plan.md` §6). Numbers are from one development workstation; they show the
order of magnitude and the headroom against each budget, not a guarantee for other hardware.

## R-04: native renderer, 4 meshes × 2048 bins × 256 history rows

Budget: p95 frame ≤ 16.7 ms (60 fps), headless, GPU time from timestamp queries.

Reproduce: `cargo bench -p sa-render --bench render` (default adapter).
`WGPU_ADAPTER_NAME=<substring>` picks an adapter; `HERTZSCAPE_SOFTWARE=1` forces the software rasterizer.
The bench (`crates/sa-render/benches/render.rs`) renders 1280×720 offscreen, pushes one new row to each of
the four meshes per frame, warms up 20 frames, then reports p95 over 300 frames. The CPU figure is wall
time per frame including push + `queue.submit` + waiting for the GPU.

| Adapter (Vulkan, RADV) | Role during the run | p95 GPU | p95 CPU wall | criterion mean | Budget |
|---|---|---|---|---|---|
| AMD Radeon AI PRO R9700 | idle compute GPU | 1.03 ms | 1.54 ms | 1.45 ms | pass (16×) |
| AMD Radeon RX 7900 XTX | also drives the desktop display | 4.3 – 6.3 ms (3 runs) | 5.5 – 8.6 ms | 4.9 – 6.7 ms | pass (2.6×) |
| llvmpipe (LLVM 21, 256-bit) | software, CPU only | 1307 ms | 1310 ms | 944 ms | fail (not a target) |

Notes:

- An earlier measurement while building the renderer (task T5) reported p95 0.81 ms. That is in line
  with the idle R9700 row; the 7900 XTX rows are slower and noisier because that GPU was also compositing
  the desktop during the runs.
- llvmpipe is listed for completeness: software rasterization is for correctness tests (golden images),
  not for live rendering.
- No wgpu validation errors were raised in any run (the bench asserts this).

## W-02: web viewer attached to a live server

`web/e2e/live.spec.ts` attaches the built viewer (`?server=ws://…/ws`) to `hertzscape serve --source
gen:multitone?f=1000&fs=192000`, 1600×900 viewport, six GL canvases with `frameloop="always"`, measured
over 5 s.

| Chromium WebGL backend | render fps (rAF) | frames ingested/s | GLF1 messages/s (3 kinds) | seq violations |
|---|---|---|---|---|
| ANGLE on Vulkan, AMD Radeon RX 7900 XTX | 60.0 (vsync cap) | 59.8 | 179.4 | 0 |
| ANGLE on SwiftShader (software) | 3.9 | 90.4 (backlog draining) | 271.3 | 0 |

On a hardware GPU the ≥ 50 fps render criterion holds. On SwiftShader it cannot: the page renders at
about 4 fps, so in that case the test reports render fps without asserting it and applies the ≥ 50 bound
to frame delivery only. The spec prints the WebGL renderer string, so the log shows which case ran.

## T-01: rtl_tcp replay soak, 2.4 MS/s

`tests/stress/sdr_soak.sh` replays a deterministic cu8 capture (`tests/stress/make_rtl_fixture.py`, three
tones at +100 kHz, −250 kHz, +600 kHz) over a local socket in the rtl_tcp protocol into
`hertzscape serve`, with the default FFT (4096, Hann, 50 % overlap, 60 Hz output). The replayer
behaves like a dongle with a 0.5 s buffer: if the server reads too slowly, samples are dropped and counted.

| Run | Duration | RSS after warmup | RSS drift | dropped_blocks | replayer drops | max backlog | frames_out rate |
|---|---|---|---|---|---|---|---|
| gate run | 60 s (10 s warmup) | 18.8 MiB | 0.32 % | 0 | 0 | 0.039 s | 181.9/s (3 kinds × 60 Hz) |

The power peak in `/api/snapshot` sat at fc + 100.1 kHz throughout (expected: the +100 kHz tone).
The full 10-minute run is `SOAK_SECONDS=600 tests/stress/sdr_soak.sh`.

Caveat: an rtl_tcp source numbers its blocks locally, so the analyzer's `dropped_blocks` cannot see
samples lost on the network or dongle side. The replayer's drop counter and the backlog column cover that
gap.
