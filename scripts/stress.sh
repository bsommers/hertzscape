#!/usr/bin/env bash
# Stress tier: run the concurrency, fault-injection and property tests over and over to shake out
# races and rare inputs that a single pass misses. The 10-minute SDR soak is its own tier
# (tests/stress/sdr_soak.sh).
# Usage: scripts/stress.sh [iterations]                         (default: 20)
# Env: STRESS_PROPTEST_CASES (100000) for the final high-volume property pass.
# Stops at the first failure and prints that run's output.
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-/datanapps/cargo-target/spectrum-analyzer}"

ITERATIONS=${1:-20}
[[ "$ITERATIONS" =~ ^[1-9][0-9]*$ ]] || { echo "stress: iterations must be a positive integer" >&2; exit 2; }

# package:test-target:extra cargo args
suites=(
  "sa-server:server_stress:"    # S-02 slow client among 32
  "sa-server:server_flow:"      # S-01/S-05 subscribe and configure
  "sa-server:server_sec:"       # S-04 auth, size and client caps
  "sa-server:server_record:"    # record start/stop
  "sa-ingest:rtl_tcp:"          # I-10/I-11 disconnects and stalls
)
if pkg-config --exists alsa 2>/dev/null; then
  suites+=("sa-ingest:audio_concurrency:--features audio") # A-01 parallel device enumeration
else
  echo "stress: SKIP audio_concurrency (no libasound headers)"
fi

log=$(mktemp)
trap 'rm -f "$log"' EXIT

run() { # run <label> <cargo test args...>
  local label=$1
  shift
  if ! cargo test --quiet "$@" >"$log" 2>&1; then
    echo "stress: FAIL $label"
    cat "$log"
    exit 1
  fi
}

# Build first so a compile error is not reported as a stress failure.
for s in "${suites[@]}"; do
  IFS=: read -r pkg test extra <<<"$s"
  read -ra args <<<"$extra"
  run "build $pkg/$test" -p "$pkg" --test "$test" "${args[@]}" --no-run
done

for ((i = 1; i <= ITERATIONS; i++)); do
  for s in "${suites[@]}"; do
    IFS=: read -r pkg test extra <<<"$s"
    read -ra args <<<"$extra"
    run "iteration $i/$ITERATIONS $pkg/$test" -p "$pkg" --test "$test" "${args[@]}"
  done
  echo "stress: iteration $i/$ITERATIONS PASS"
done

# Property tests that use the default case count (an explicit ProptestConfig wins over the env var).
export PROPTEST_CASES=${STRESS_PROPTEST_CASES:-100000}
echo "stress: property tests with $PROPTEST_CASES cases"
run "proptest sa-ingest/fuzz" -p sa-ingest --test fuzz --release
run "proptest sa-proto/p01_roundtrip" -p sa-proto --test p01_roundtrip --release

echo "stress: PASS ($ITERATIONS iterations of ${#suites[@]} suites)"
