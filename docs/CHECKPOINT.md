# Checkpoint — 2026-12-03
- Spec/plan/contracts: specs/001-neon-spectrum/. Tracker: .tracker/ served on :8791 (LAN).
- Done: T0 scaffold (commit 7218dc0). sa-core holds shared types + Source trait.
- Running wave 1: T1 sa-dsp, T2 sa-proto, T3 sa-shaders, T4 sa-ingest (agents don't commit; orchestrator commits per wave).
- Next waves: W2 = T5 sa-render (T1,T3), T6 sa-wasm+TS decoder (T1,T2), T7 server+CLI (T2,T4), T8 web viewer (T3,T6 — start web shell early).
- Added T13 (f64 precision, wire v1.1 TLV 4) and T14 (zoom FFT), after T7; plan §10. scripts/tracker_add.py adds/retitles tracker tasks.
  W3 = T9 Iced client (T5,T7), T10 electron (T7,T8), T11 gpui (T5,T7). W4 = T12 integration.
- Remote build host refused SSH; building locally with CARGO_TARGET_DIR=/datanapps/cargo-target/spectrum-analyzer.
- 2026-12-03 later: T1–T4 done+committed (efcbc16). T5 render, T6 wasm, T7 server+CLI running. Builds go to the remote host via `HERTZSCAPE_BUILD_HOST=<host> HERTZSCAPE_REMOTE_DIR=sync-<task> scripts/remote.sh …` (GPU/browser tests local).
- Dashboards (LAN): build-tracker :8791 (`serve.py`), gantt-swarm-tracker :4797 (`~/src/tools/gantt-swarm-tracker/bin/serve.mjs --root . --host 0.0.0.0 --port 4797`), fed by `scripts/gantt_bridge.py` (background). Port 4780 is another project's tracker.
- Name: Hertzscape (commit 341025f). Running: T5 render (pinned to wgpu 27 for Iced), T7 server+CLI, T8 web, T9 Iced client, T10 Electron, T11 GPUI. Remaining after: T12 integration (+D-11 done), T13 f64 precision (after T7), T14 zoom FFT.
- Env: HERTZSCAPE_BUILD_HOST / HERTZSCAPE_REMOTE_DIR (legacy GRIDLINE_* accepted by scripts/remote.sh).
- T5+T7 committed (6af71c7). Running: T8 web, T9 Iced, T10 Electron, T11 GPUI; TR1/TR2 tracker ports in /datanapps/work/trackers/* worktrees (branches from origin; orchestrator commits/pushes: main where safe, PR where owner has overlapping local edits).
- T13 (f64 precision) deferred until T8–T11 land: its SpectrumFrame constructor refactor would break in-flight agents.
- Follow-up: wire `hertzscape analyze --png` to sa-render (T7 left it as "no renderer").
- Token collector (scripts/token_collector.py, bg) + .tracker/agents.map.json (local, gitignored) feed gantt token lanes.
