# Hertzscape

A neon, Tron-style spectrum analyzer. A Rust DSP core feeds glowing 3D meshes, waterfalls, band strips, scopes, constellations and tunnels, live from audio, files, network streams and SDR.

![Web viewer](docs/assets/web-dashboard.png)

## What's in the box

| Part | Path | What it does |
|---|---|---|
| DSP core | `crates/sa-dsp` | Windowed FFT, averaging, peak detection, zoom FFT (`--zoom CENTER:SPAN`) |
| Ingest | `crates/sa-ingest` | Generators, WAV/raw files, audio input, TCP/WebSocket streams, rtl_tcp (SoapySDR behind the `sdr` feature) |
| Wire format | `crates/sa-proto` | `GLF1` binary spectrum frames over WebSocket |
| Renderer | `crates/sa-render`, `crates/sa-shaders` | wgpu renderer for the neon views; also renders headless PNGs |
| Server + CLI | `crates/sa-server`, `apps/cli` | `hertzscape` hub: WebSocket + REST + bundled web viewer |
| Web viewer | `web/` | React + react-three-fiber on [lumagrid](https://github.com/bsommers/lumagrid) |
| Native clients | `apps/client` (Iced), `apps/gpui` (GPUI) | Desktop viewers sharing the wgpu renderer |
| Desktop shell | `electron/` | Electron app that runs `hertzscape serve` as a sidecar |
| WASM | `crates/sa-wasm` | The DSP core in the browser |

| Iced client | GPUI app |
|---|---|
| ![Iced client](docs/assets/iced-client.png) | ![GPUI app](docs/assets/gpui-app.png) |

## Quick start

```bash
# Build the CLI and analyze a test signal offline
cargo run -p hertzscape -- analyze 'gen:multitone?f=1000&fs=48000' --json out.json

# Serve the hub with the web viewer (build web/ first, see below)
cargo run -p hertzscape -- serve --source 'gen:sine?f=1000'

# Other commands
cargo run -p hertzscape -- sources     # list sources and devices
cargo run -p hertzscape -- record ...  # record raw samples (.cf32 / .wav)
cargo run -p hertzscape -- pipeline --emit d2   # pipeline diagram
cargo run -p hertzscape -- --help
```

Native clients: `cargo run -p hertzscape-client` (Iced) and `cargo run -p hertzscape-gpui` (GPUI; needs `libxkbcommon-x11-dev` on Linux).

### Web viewer

The web viewer depends on [lumagrid](https://github.com/bsommers/lumagrid) as a sibling checkout (`web/package.json` points at `../../graphics/lumagrid`). Clone it there, then:

```bash
cd web && npm install && npm run build   # output in web/dist, served by `hertzscape serve`
npm run dev                               # or a Vite dev server
```

### Electron

```bash
cd electron && npm install && npm start
```

## Keyboard

`1`-`7` pick a view · `m` add a mesh · `x` remove · `space` pause · `←/→` seek · `[ ]` FFT size · `w` window · `z`/`Z` zoom (native) · `s` snapshot · `r` record · `o` open

## Testing

`scripts/verify.sh` runs the layered gate: fmt, clippy, Rust tests, web unit and Playwright tests, Electron tests, and the surface coverage check. `scripts/verify.sh --full` adds benchmarks, the SDR soak and fuzzing. Build scripts default `CARGO_TARGET_DIR` to a path on the author's machine; set it yourself.

## Docs

- Spec, plan and contracts: [`specs/001-neon-spectrum/`](specs/001-neon-spectrum/)
- Performance notes: [`docs/perf.md`](docs/perf.md)
- Diagrams: [`docs/diagrams/`](docs/diagrams/)

## License

Apache License 2.0. See [LICENSE](LICENSE).
