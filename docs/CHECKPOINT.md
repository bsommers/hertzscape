# Checkpoint: 2026-12-10 (v0.1.6 released; all work committed and pushed)

## Project
**Hertzscape**, a neon Tron-style spectrum analyzer: a Rust DSP core with server and CLI, plus four front-ends (web, Iced, Electron, GPUI).
- Spec, plan and contracts: `specs/001-neon-spectrum/` (plan.md §4 contracts, §6 test matrix, §10 precision roadmap; rust-api.rs is authoritative).
- Agent rules: `AGENTS.md`, symlinked as `CLAUDE.md`. Internal crate names `sa-*` and the wire magic `GLF1` stay unchanged on purpose.

## Task state
| Task | State | Notes |
|---|---|---|
| T0 scaffold, T1 sa-dsp, T2 sa-proto, T3 sa-shaders, T4 sa-ingest, T6 sa-wasm | done, committed | |
| T5 sa-render | done, committed | wgpu **27** (to match iced 0.14); 7 lavapipe goldens; p95 GPU 0.81 ms (4 meshes) |
| T7 sa-server + `hertzscape` CLI | done, committed | `analyze --png` wired to sa-render (55a5b51) |
| T10 Electron | done, committed | token via `HERTZSCAPE_TOKEN` env + preload bridge; CSP allows only the sidecar ws |
| T8 web viewer | done, committed | 7 plugins, vitest 112, Playwright 9; Electron 13/13 against web/dist; `r` record not implemented, W-02 left for T12 |
| T9 Iced client | done, committed | 889c649; 22 tests; C-01 0 drops |
| T11 GPUI app | done, committed | gpui git rev e0c88ef2; G-01 59.4 fps; 42 tests |
| T12 integration/soak/perf | done, committed | 025b3c7: W-02 60 fps, T-01 0 drops, R-04 p95 1.03 ms; found rtl_tcp reconnect bug, fixed 40f95d3 (S-07) |
| T13 f64 precision (wire v1.1, TLV 4) | done, merged e90f663 | SpectrumFrame #[non_exhaustive] + builder; PR-01 err 0.122 Hz; 248 Rust + 121 web tests |
| T14 zoom FFT | done, merged | 11897f7: Z-01..Z-04 pass; zoom on CLI/configure/web/Iced/GPUI; 281 Rust + 125 web + 13 e2e + 21 Electron after merge |
| TR1 gantt-swarm-tracker port | done | PR bsommers/gantt-swarm-tracker#1 merged 0b483c3; :4797 now served from the worktree; song in out/songs |
| X01 surface coverage tags | done, committed | 7526aec: 47/58 pairs covered. Electron viewer auth bug + menu labels fixed 4e195a6 |
| G1 (Rust gaps) / G2 (web+Electron gaps) | done, committed | dd430dc / c64ff0d: record route (confined, capped), CLI multi-mesh + --start/--end, source pickers, pipeline SVG, recording. X-01 64/64, strict in verify.sh |
| TR2 build/swarm/meta-dev tracker ports | done | build-tracker pushed to main fcd671f; swarm-tracker PR #1 merged 55da81a; meta-dev-trackers PR #1 merged 2ba823c |
| PAGES GitHub Pages site | done | docs/index.html + live demo (docs/demo, ?demo=1), explorer from site.json (scripts/build_pages.mjs, --check in verify `pages`), md viewer in site/ (smoke tests) |
| INSTALL installer + service | done | scripts/install.sh (--local/--global/--prefix, --service systemd user/system unit + env file, --no-audio), `hertzscape doctor`, Electron .deb sidecar + chrome-sandbox 4755 fixes; scripts/start.sh; audio is a default CLI feature |

The orchestrator verifies each agent's report itself (tests on the build host, or locally for GPU/browser), then commits. Agents never commit.

## When TR1 finishes
- Review the diff, then run `npm test` in the worktree.
- Commit there. Push the branch and **open a PR** against bsommers/gantt-swarm-tracker main. The owner has uncommitted edits to `dashboard/index.html` in `~/src/tools/gantt-swarm-tracker`, so it stays a PR unless the user says merge. Push with the bsommers token per command: `GH_BS_TOKEN=$(gh auth token --user bsommers)` plus a credential.helper that echoes it. Never `gh auth switch`.
- Then restart the gantt server (:4797) with `--claude-tokens` if useful, and report:
  - the song files in `out/songs/` (hertzscape-build-*.wav/.mp3), which are a re-render from the event and token history, not a recording;
  - the root cause of the missing token display.
- `~/src/gantt-swarm-tracker` is a stale second clone of the same repo. Pull it ff-only only if clean.

## Running background processes (restart if missing)
- build-tracker dashboard: `python3 ~/src/tools/build-tracker/serve.py --dir .tracker --host 0.0.0.0 --port 8791`, at http://<lan-ip>:8791
- gantt dashboard (from the PR worktree until merged): `node /datanapps/work/trackers/gantt-swarm-tracker/bin/serve.mjs --root . --host 0.0.0.0 --port 4797 --code-dirs crates,apps,web,shaders,electron`, at http://<lan-ip>:4797 (port 4780 belongs to another project)
- `scripts/gantt_bridge.py --interval 2` mirrors status.json → gantt events and plan.
- `scripts/token_collector.py --interval 5` reads usage fields from the transcripts listed in `.tracker/agents.map.json` (local, gitignored; maps task → transcript path, which identifies each agent) and writes `.tracker/tokens/` and `token-timeline.jsonl`.
- New agents: `scripts/tracker_add.py <ID> "<title>"`, add a transcript path to agents.map.json, and add WAVE/ROLE entries in `scripts/gantt_plan.py`.

## Build host
- Use `HERTZSCAPE_BUILD_HOST=<build-host> HERTZSCAPE_REMOTE_DIR=sync-<task> scripts/remote.sh <cmd>`. It rsyncs, runs remotely, and falls back to local.
- Reachability is intermittent: plain `ssh <build-host>` usually works, `-4` is refused, and the `.local` name worked for T7. Never write the host name into repo files.
- GPU/visual tests, browser tests, Electron and GUI screenshots run locally (AMD RADV GPUs + lavapipe).

## Decisions (with reasons)
- Name: Hertzscape ("gridline" was taken on crates.io and npm; Tron and Lightcycle avoided as trademarks).
- Rust UI: Iced (user). sa-render is pinned to wgpu 27 so Iced's shader widget shares the device.
- Parity: `sa_dsp::FftBackend::Scalar` is a runtime switch, not a cargo feature, so workspace feature unification can't undo it. sa-wasm forces it. Max diff 1.9e-5 dB over 140 dB.
- Precision: f32 is fine for v1. T13 adds f64 peak TLV 4 and T14 adds zoom FFT (plan §10).
- Pricing (all trackers): Claude 5 list prices as of 2026-11-03 plus legacy rows; cache writes ×2.0 (1-hour TTL), or ×1.25 with `TRACKER_CACHE_TTL=5m`. An unknown version is priced as its family's newest and flagged unverified.

## Open follow-ups
- Electron: "Open Server URL" needs the CSP widened for remote servers. A SIGKILL of the main process can orphan the sidecar.
- sa-ingest: the `sdr` feature has never been compiled (no libSoapySDR here).
- Tunnel view renders as a Mesh3d, because mesh_surface.wgsl has no cylindrical mapping.
- meta-dev-trackers: `tests/fixtures/existing-tracker` was never committed (2 gate stages fail on origin/main). The studio could get token-rate melody (about half a day).
- Workspace warning: unused `rust-version` in `[workspace.package]` (harmless).
- Pages: KaTeX 0.16 low-severity advisory (fix needs 0.19, breaking); architecture.svg labels are faint on the dark site.
- After any web/ change: `cd web && npm run build && node scripts/build_pages.mjs` (docs/demo is a copy of web/dist).
- Electron dev on this host needs `npm run setup-sandbox` once (sudo), not yet run by the user.
- GitHub Pages enabled 2026-12-04 (main, /docs): https://bsommers.github.io/hertzscape/ (built, site and /demo/ return 200).
- Electron .deb verified on a real install 2026-12-04: postinst set /opt/Hertzscape/chrome-sandbox root 4755, `hertzscape-desktop` launches and works. (apt needs an absolute or `./`-from-repo-root path.)
- Release v0.1.0 published 2026-12-04 (tag on main): .deb + AppImage rebuilt from the tagged commit + SHA256SUMS; https://github.com/bsommers/hertzscape/releases/tag/v0.1.0
- Pages hero has a "Download the app" button (releases/latest) and a desktop-app quickstart recipe.
- v0.1.0 also has macOS arm64/x64 .dmg and Windows x64 NSIS .exe, built by .github/workflows/release-desktop.yml (workflow_dispatch tag=...; bundles docs/demo as web/dist; ad-hoc signed / unsigned; smoke-tested sidecar only, UI untested on real hardware). SHA256SUMS merged.
- Web viewer builds from a fresh clone (web/scripts/ensure-wasm.mjs prebuild + tsconfig paths pinning React types); CI guard .github/workflows/web-clean-build.yml. Clean build is byte-identical to docs/demo. doctor audio remedy is per-OS (N-07). Electron tests set HERTZSCAPE_ALLOW_MULTI=1 so a running installed app no longer breaks them.
- v0.1.1 (2026-12-05): version bumped in Cargo.toml and the electron/ and web/ package.json files. Released with all platforms (7 assets). Audio enumeration hang fixed after the tag: process-wide lock around cpal open/enumerate/close in sa-ingest audio.rs (PipeWire ALSA plugin deadlock in snd_pcm_close), test A-01; ships in the next release.
- v0.1.2 (2026-12-05): released with all platforms (7 assets, merged SHA256SUMS), tag 6c8717c; ships the audio enumeration hang fix. Workflow run 47563744661 all green. https://github.com/bsommers/hertzscape/releases/tag/v0.1.2
- Electron app icon (3ad9a51): electron/build/ (icon.svg source, icons/ hicolor set, icon-mac.png padded, icon.ico); regenerate with electron/scripts/make-icons.sh.
- v0.1.3 (2026-12-05): released, 7 assets, workflow run 47586265194 green. Windows .exe had no embedded icon (signAndEditExecutable:false also skipped resedit); fixed after the tag with win.signExecutable:false (verified locally: 7 icon sizes + version info in Hertzscape.exe). Ships in the next release.
- v0.1.4 (2026-12-05): released, 7 assets, workflow run 47595867253 green; released Windows installer unpacked and Hertzscape.exe verified to carry the icon (7 sizes) and version 0.1.4.
- FIXED 97c3c2f: sa-render tests serialize GPU use (edge binary segfaulted ~1/3 runs in parallel).
- Web has no zoom key (Zoom input only; +/- are camera zoom); Iced has no --zoom flag (z/Z keys only).

## Status 2026-12-04
- All tasks T0-T14, X01, G1, G2 committed. `scripts/verify.sh` (default tier) PASS locally.
- Local GPUI link needs `libxkbcommon-x11.so` (package libxkbcommon-x11-dev). Workaround without sudo:
  `LIBRARY_PATH=/datanapps/claude-tmp/libshim` (symlink to the .so.0). User may install the package.
- Not yet run: `verify.sh --full` (bench, 10-min SDR soak, fuzz).
- Published 2026-12-04: public https://github.com/bsommers/hertzscape (remote `github`, main tracks it). History was rewritten to drop host name, LAN IP and home paths; the old local history is on branch `pre-publish-history`. Push with the bsommers token per command. License: Apache-2.0.
- Possible next work (none started): GitHub repo + README/showcase, release binaries, web zoom key, Iced --zoom flag,
  Tunnel cylindrical shader, Electron remote-server CSP, compile-check the sa-ingest `sdr` feature.

## Resume here (2026-12-06)
- State: main == github/main at the v0.1.4 checkpoint commit; tags v0.1.0..v0.1.4 pushed; nothing uncommitted.
- Release recipe: bump versions (Cargo.toml, electron/web package.json, docs/assets/data/site.json, docs/index.html), `cargo update -w`, refresh both lockfiles, rebuild web + `node scripts/build_pages.mjs`, `scripts/verify.sh`, commit, annotated tag, push; build the Linux packages locally (`cargo build --release -p hertzscape`, `cd electron && npm run dist`); `gh release create` with deb, AppImage and SHA256SUMS; then `gh workflow run release-desktop.yml -f tag=vX.Y.Z` for macOS and Windows.
- Open ideas (none started): real-hardware test of the macOS and Windows apps; macOS notarization and Windows signing (need certificates); `scripts/verify.sh --full` (bench, SDR soak, fuzz) never run; web zoom key; Iced `--zoom` flag.

## Resume here (2026-12-10, v0.1.5 released)
- State: v0.1.5 tagged, pushed and published (deb, AppImage, both dmg, Windows exe, SHA256SUMS verified). No background work running.
- Done this session: `scripts/stress.sh`, `scripts/fuzz.sh`, `fuzz/`; fixed the FLAC unbounded allocation (`crates/sa-ingest/src/flac.rs`).
- Local gaps: `hertzscape-gpui` does not link here (libxkbcommon-x11), so build the full workspace on the remote build host; render tests need a GPU, so run them locally. `tests/stress/sdr_soak.sh` reuses an existing debug binary and can test a stale build.
- Open ideas (none started): real-hardware test of the macOS and Windows apps; macOS notarization and Windows signing; web zoom key; Iced `--zoom` flag.

## Resume here (2026-12-10, after the zoom keys)
- Added after v0.1.5 (not released): web `z`/`Z` zoom keys and Iced `--zoom CENTER:SPAN`. Iced fmt/clippy/test passed on the build host; web vitest 145 and the browser tests passed. Electron tests and the Iced window were not run.
- Pushed to github/main; no background agents running.
- Open ideas: real-hardware test of the macOS and Windows apps; macOS notarization and Windows signing; Tunnel cylindrical shader; Electron remote-server CSP and sidecar orphan on SIGKILL; compile-check the sa-ingest `sdr` feature.
- The "When TR1 finishes" and older open-idea notes above are historical.

## Resume here (2026-12-10, v0.1.6 released)
- v0.1.6 tagged, pushed and published (deb, AppImage, both dmg, Windows exe, SHA256SUMS verified; workflow run 48672776124). Ships the web `z`/`Z` zoom keys and Iced `--zoom`. `scripts/verify.sh` default tier passed before tagging. No background work running.
- Not tested: macOS and Windows apps on real hardware; the Iced window by eye.
