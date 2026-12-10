# scripts/
| Script | Purpose |
|---|---|
| verify.sh | Tiered gate: `--quick` (smoke+unit+security), default (+integration/system/visual/pages), `--full` (+perf/stress/fuzz) |
| stress.sh | Repeat the concurrency, fault and property tests (`scripts/stress.sh [iterations]`) |
| fuzz.sh | cargo-fuzz every untrusted-input parser (`scripts/fuzz.sh [seconds] [target...]`); needs nightly + cargo-fuzz |
| remote.sh | Run any command on the remote build host named by `$HERTZSCAPE_BUILD_HOST` (rsync source, run there); local fallback |
| check_generated.sh | Drift check for generated files (control schema, golden frames, GLSL/palettes) |
| build_wasm.sh | Build sa-wasm into web/src/wasm/pkg (T6) |
| build_pages.mjs | Generate the Pages site data (docs/assets/data/site.json), mirror docs into docs/md/, copy web/dist to docs/demo/; `--check` fails if stale |
| check_pages_links.mjs | Fail on broken relative links in docs/index.html and the demo |
| tracker_add.py | Add/retitle build-tracker tasks without resetting progress |
| gantt_plan.py | Generate .tracker/plan.json (waves → phases, tasks → agents) for gantt-swarm-tracker |
| gantt_bridge.py | Mirror build-tracker status log into gantt event files (backfills, then polls) |
