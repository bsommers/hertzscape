#!/usr/bin/env bash
# Coverage-guided fuzzing of every parser of untrusted input (targets in fuzz/fuzz_targets/).
# Usage: scripts/fuzz.sh [seconds-per-target] [target...]      (default: 60 s, all targets)
# Needs a nightly toolchain and cargo-fuzz. Corpus and crash inputs are kept under
# $CARGO_TARGET_DIR (fuzz-corpus/, fuzz-artifacts/), so later runs start where this one stopped.
# Env: FUZZ_RSS_MB (2048), FUZZ_MAX_LEN (65536).
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-/datanapps/cargo-target/spectrum-analyzer}"

SECONDS_PER_TARGET=${1:-60}
[[ $# -gt 0 ]] && shift
[[ "$SECONDS_PER_TARGET" =~ ^[1-9][0-9]*$ ]] || { echo "fuzz: seconds must be a positive integer" >&2; exit 2; }

cargo +nightly --version >/dev/null 2>&1 || { echo "fuzz: nightly toolchain missing (rustup toolchain install nightly)" >&2; exit 2; }
cargo +nightly fuzz --version >/dev/null 2>&1 || { echo "fuzz: cargo-fuzz missing (cargo install cargo-fuzz)" >&2; exit 2; }

targets=("$@")
if [[ ${#targets[@]} -eq 0 ]]; then
  for f in fuzz/fuzz_targets/*.rs; do t=${f##*/}; targets+=("${t%.rs}"); done
fi

# Checked-in files that give a target a realistic starting point.
seeds() {
  case "$1" in
    frame_decode) echo tests/fixtures/frames ;;
    audio_file | sigmf_meta | csv) echo crates/sa-ingest/tests/fixtures/ingest ;;
  esac
}

fail=()
for t in "${targets[@]}"; do
  corpus="$CARGO_TARGET_DIR/fuzz-corpus/$t"
  artifacts="$CARGO_TARGET_DIR/fuzz-artifacts/$t"
  mkdir -p "$corpus" "$artifacts"
  extra=()
  seed=$(seeds "$t")
  [[ -n "$seed" && -d "$seed" ]] && extra=("$seed")
  echo "fuzz: $t for ${SECONDS_PER_TARGET}s"
  # libFuzzer writes new inputs into the first directory only; seed directories are read.
  if cargo +nightly fuzz run "$t" "$corpus" "${extra[@]}" -- \
    -max_total_time="$SECONDS_PER_TARGET" -rss_limit_mb="${FUZZ_RSS_MB:-2048}" \
    -max_len="${FUZZ_MAX_LEN:-65536}" -timeout=10 -print_final_stats=1 \
    -artifact_prefix="$artifacts/" >"$artifacts/last.log" 2>&1; then
    echo "fuzz: $t PASS ($(grep -E '^stat::number_of_executed_units' "$artifacts/last.log" | awk '{print $2}') runs)"
  else
    echo "fuzz: $t FAIL; see $artifacts/last.log"
    # The cause and the saved input; the full backtrace stays in the log.
    grep -E 'ERROR|panicked at|^SUMMARY|Test unit written' "$artifacts/last.log" || tail -n 30 "$artifacts/last.log"
    fail+=("$t")
  fi
done

if [[ ${#fail[@]} -gt 0 ]]; then
  echo "fuzz: FAIL (${fail[*]})"
  exit 1
fi
echo "fuzz: PASS (${#targets[@]} targets)"
