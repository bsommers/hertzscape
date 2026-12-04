# Hertzscape — agent rules
- Spec/plan/contracts: `specs/001-neon-spectrum/` (plan.md §4 contracts, §6 test matrix). `crates/sa-core` is the contract: do not change its public types without noting it in your report.
- Work ONLY in the crate/dir your task owns. Do not edit Cargo.toml members or other crates; add deps only to your own crate's Cargo.toml (workspace.dependencies may be appended to, never edited).
- Tests first from the matrix IDs (name tests with the ID, e.g. `fn d01_sine_peak_bin`).
- Builds: prefer the remote Linux build host: `HERTZSCAPE_BUILD_HOST=<given in your brief> HERTZSCAPE_REMOTE_DIR=sync-<task-id> scripts/remote.sh cargo test -p <your-crate>` (syncs source, runs there, falls back to local). GPU/visual tests, browser tests and anything needing a display run locally. Local builds: `export CARGO_TARGET_DIR=/datanapps/cargo-target/spectrum-analyzer` (never /tmp).
- Gate: `cargo fmt -p <crate>`, `cargo clippy -p <crate> -- -D warnings`, `cargo test -p <crate>` must pass before you report done.
- Do NOT run git commit; the orchestrator commits per wave.
## Build tracker
Report progress with `python3 ~/src/tools/build-tracker/track.py --dir ./.tracker set <task-id> running "<note>"` when you start and at milestones, and `done`/`failed` with a one-line note at the end. Never edit status.json.
