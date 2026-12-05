#!/usr/bin/env bash
# Build crates/sa-wasm for the browser and write the wasm-bindgen ES module to
# web/src/wasm/pkg/ (gitignored). Idempotent. Usage: scripts/build_wasm.sh [--debug]
# Needs: rustup target wasm32-unknown-unknown and wasm-bindgen-cli matching Cargo.lock
# (installed automatically when missing or mismatched).
set -euo pipefail
cd "$(dirname "$0")/.."
# Default: the author's shared target dir when it exists, else the workspace's own target/.
if [[ -z "${CARGO_TARGET_DIR:-}" ]]; then
  if [[ -d /datanapps/cargo-target ]]; then CARGO_TARGET_DIR=/datanapps/cargo-target/spectrum-analyzer
  else CARGO_TARGET_DIR="$PWD/target"; fi
fi
export CARGO_TARGET_DIR
PROFILE=release
[[ "${1:-}" == "--debug" ]] && PROFILE=debug
OUT=web/src/wasm/pkg

want=$(awk '/^name = "wasm-bindgen"$/ {getline; gsub(/version = |"/, ""); print; exit}' Cargo.lock)
[[ -n "$want" ]] || { echo "wasm-bindgen not found in Cargo.lock" >&2; exit 1; }

if ! rustup target list --installed 2>/dev/null | grep -qx wasm32-unknown-unknown; then
  rustup target add wasm32-unknown-unknown
fi
have=$(wasm-bindgen --version 2>/dev/null | awk '{print $2}' || true)
if [[ "$have" != "$want" ]]; then
  echo "installing wasm-bindgen-cli $want (found: ${have:-none})"
  cargo install wasm-bindgen-cli --version "$want" --locked
fi

flags=(--lib -p sa-wasm --target wasm32-unknown-unknown)
[[ $PROFILE == release ]] && flags+=(--release)
cargo build "${flags[@]}"

rm -rf "$OUT"
mkdir -p "$OUT"
wasm-bindgen --target web --out-dir "$OUT" --out-name sa_wasm \
  "$CARGO_TARGET_DIR/wasm32-unknown-unknown/$PROFILE/sa_wasm.wasm"
echo "wrote $OUT ($(du -h "$OUT/sa_wasm_bg.wasm" | cut -f1))"
