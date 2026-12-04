#!/usr/bin/env bash
# Regenerates every generated artifact into a temp dir and diffs it against the checked-in copy.
# Exit 1 on drift. Usage: scripts/check_generated.sh
# To fix drift, run the generator printed next to the failing file.
set -uo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-/datanapps/cargo-target/spectrum-analyzer}"
TMP_ROOT="${CLAUDE_CODE_TMPDIR:-/datanapps/claude-tmp}"
[[ -d "$TMP_ROOT" && -w "$TMP_ROOT" ]] || TMP_ROOT="$CARGO_TARGET_DIR"
mkdir -p "$TMP_ROOT"
OUT="$(mktemp -d "$TMP_ROOT/check-generated.XXXXXX")" || exit 2
trap 'rm -rf "$OUT"' EXIT
FAIL=0

# check <label> <checked-in path> <regenerated path> <fix command>
check() {
  if diff -ru "$2" "$3" >"$OUT/diff.txt" 2>&1; then
    echo "generated OK: $1"
  else
    echo "DRIFT: $1 ($2) differs from generator output; fix: $4" >&2
    head -n 40 "$OUT/diff.txt" >&2
    FAIL=1
  fi
}

# --- sa-proto: control-channel JSON Schema (T2) ---
cargo run -q -p sa-proto --bin gen-schema -- "$OUT/control.schema.json" || exit 2
check control.schema.json specs/001-neon-spectrum/contracts/control.schema.json "$OUT/control.schema.json" \
  "cargo run -p sa-proto --bin gen-schema -- specs/001-neon-spectrum/contracts/control.schema.json"

# --- sa-proto: golden GLF1 frame fixtures (T2) ---
cargo run -q -p sa-proto --bin gen-fixtures -- "$OUT/frames" || exit 2
check "frame fixtures" tests/fixtures/frames "$OUT/frames" \
  "cargo run -p sa-proto --bin gen-fixtures -- tests/fixtures/frames"

# --- OTHER GENERATORS: append below this line ---
# Pattern: run the generator into "$OUT/<name>", then
#   check <label> <checked-in path> "$OUT/<name>" "<command that regenerates it in place>"
# --- end of generators ---

exit $FAIL
