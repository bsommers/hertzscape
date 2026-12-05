# Hertzscape

[![Release](https://img.shields.io/github/v/release/bsommers/hertzscape)](https://github.com/bsommers/hertzscape/releases/latest) [![License](https://img.shields.io/github/license/bsommers/hertzscape)](LICENSE)

A neon, Tron-style spectrum analyzer. A Rust DSP core feeds glowing 3D meshes, waterfalls, band strips, scopes, constellations and tunnels, live from audio, files, network streams and SDR.

**Website and live demo: <https://bsommers.github.io/hertzscape/>** (the web viewer runs in your browser, no install: [launch the demo](https://bsommers.github.io/hertzscape/demo/?demo=1)).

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

## Install

**Download the desktop app:** [latest release](https://github.com/bsommers/hertzscape/releases/latest): Linux (`.deb`, AppImage), macOS (Apple Silicon and Intel `.dmg`) and Windows (x64 installer), with `SHA256SUMS`. The macOS and Windows builds are unsigned; the release notes say how to open them. On Debian or Ubuntu:

```bash
sudo apt install ./hertzscape-electron_*_amd64.deb   # the ./ (or a full path) is required
hertzscape-desktop
```

Or install from source:

```bash
scripts/install.sh                          # CLI + web viewer into ~/.local (no root), live audio on
scripts/install.sh --with-client            # also the Iced client + menu entry (--with-gpui for GPUI)
scripts/install.sh --service                # also a systemd user service for the hub
sudo scripts/install.sh --global --service  # /usr/local + a hardened system service (never calls sudo itself)
scripts/install.sh --prefix ~/opt/hertzscape
scripts/install.sh --dry-run                # show what would change
scripts/install.sh --uninstall              # remove exactly what was installed (same scope flags)
```

Then `hertzscape doctor` checks the web viewer, audio, GPU, d2, SDR, port and sandbox and prints a fix for each problem.

- **Audio** is built in by default and needs the ALSA headers on Linux (`sudo apt install libasound2-dev`); `--no-audio` skips it. `--features sdr` adds SoapySDR (`libsoapysdr-dev`).
- **Service:** `--service` installs `hertzscape.service` plus a settings file (`~/.config/hertzscape/hertzscape.env`, or `/etc/hertzscape/hertzscape.env` with `--global`) holding the `serve` arguments, e.g. `--source audio:default`. Enable it with `systemctl --user enable --now hertzscape` (`sudo systemctl enable --now hertzscape` for `--global`). The system unit runs as a throwaway user with a read-only system. Uninstall stops the service and keeps your settings file.
- **Desktop app:** `--desktop` builds the Electron `.deb` and AppImage into `electron/release/` and prints the install command (`sudo apt install ./electron/release/hertzscape-electron_*.deb`). On Ubuntu 23.10+, where AppArmor restricts user namespaces, use the `.deb`: an AppImage cannot ship a setuid sandbox.

An installed `hertzscape serve` finds the web viewer on its own (`--web-dir`, `$HERTZSCAPE_WEB_DIR`, `./web/dist`, `<bin>/../share/hertzscape/web`, `$XDG_DATA_HOME/hertzscape/web`).

## Run from a checkout

`scripts/start.sh` builds what is needed and starts it; Ctrl-C stops everything it started.

```bash
scripts/start.sh                    # hub + web viewer, opens the browser
scripts/start.sh dev                # hub + Vite dev server (hot reload)
scripts/start.sh client             # Iced client (--connect: start a hub and attach)
scripts/start.sh gpui               # GPUI app (needs libxkbcommon-x11-dev on Linux)
scripts/start.sh desktop            # Electron app
scripts/start.sh --source audio:default --port 7900 --no-open
```

Or use the CLI directly:

```bash
cargo run -p hertzscape -- analyze 'gen:multitone?f=1000&fs=48000' --json out.json   # offline analysis
cargo run -p hertzscape -- serve --source 'gen:sine?f=1000'   # hub; open http://127.0.0.1:7878/
cargo run -p hertzscape -- sources                # list sources and audio devices
cargo run -p hertzscape -- record ...             # record raw samples (.cf32 / .wav)
cargo run -p hertzscape -- pipeline --emit d2     # pipeline diagram
cargo run -p hertzscape -- doctor                 # environment check
```

### Web viewer

The web viewer depends on [lumagrid](https://github.com/bsommers/lumagrid) as a sibling checkout (`web/package.json` points at `../../graphics/lumagrid`). Clone it there, then:

```bash
cd web && npm install && npm run build   # output in web/dist, served by `hertzscape serve`
                                          # (first builds the DSP to WASM: needs cargo + rustup)
npm run dev                               # or a Vite dev server
```

### Electron

```bash
cd electron && npm install && npm start
```

On Ubuntu 23.10+ `npm start` first checks that Chromium's sandbox can start. If AppArmor blocks it, run `npm run setup-sandbox` once (sudo; installs an AppArmor profile for this checkout's Electron binary and keeps the sandbox on), or use `HERTZSCAPE_NO_SANDBOX=1 npm start` for a development-only run without it.

## Keyboard

`1`-`7` pick a view · `m` add a mesh · `x` remove · `space` pause · `←/→` seek · `[ ]` FFT size · `w` window · `z`/`Z` zoom (native) · `s` snapshot · `r` record · `o` open

## Testing

`scripts/verify.sh` runs the layered gate: fmt, clippy, Rust tests, web unit and Playwright tests, Electron tests, the surface coverage check, and the Pages site check (generated data and demo up to date, no broken links). `scripts/verify.sh --full` adds benchmarks, the SDR soak and fuzzing. Build scripts default `CARGO_TARGET_DIR` to a path on the author's machine; set it yourself.

## Docs

- Spec, plan and contracts: [`specs/001-neon-spectrum/`](specs/001-neon-spectrum/)
- Performance notes: [`docs/perf.md`](docs/perf.md)
- Diagrams: [`docs/diagrams/`](docs/diagrams/)
- Website: <https://bsommers.github.io/hertzscape/>, served from [`docs/`](docs/). `node scripts/build_pages.mjs` regenerates its data (`docs/assets/data/site.json`, from Cargo.toml, `contracts/surfaces.md`, the CLI and the web keymap), mirrors the Markdown docs into `docs/md/` and copies the built web viewer (`web/dist`) to `docs/demo/`; `--check` reports anything stale. The Markdown viewer and the browser smoke tests live in [`site/`](site/) (`cd site && npm ci && npm run build && npm test`).

## License

Apache License 2.0. See [LICENSE](LICENSE).
