#!/usr/bin/env bash
# Run a command on the remote Linux build host, falling back to local.
# Host comes from $HERTZSCAPE_BUILD_HOST (legacy GRIDLINE_BUILD_HOST also accepted) (set outside the repo); unset → run locally.
# Usage: scripts/remote.sh <command...>     e.g. scripts/remote.sh cargo test --workspace
set -uo pipefail
cd "$(dirname "$0")/.."
H="${HERTZSCAPE_BUILD_HOST:-${GRIDLINE_BUILD_HOST:-}}"
SSH=(ssh -o BatchMode=yes -o ConnectTimeout=8)
if [[ -n "$H" ]] && "${SSH[@]}" "$H" true 2>/dev/null; then
  RD="${HERTZSCAPE_REMOTE_DIR:-${GRIDLINE_REMOTE_DIR:-spectrum-analyzer-sync}}"; RDIR="~/src/$RD"
  rsync -a --delete --exclude .git --exclude target --exclude node_modules --exclude .tracker \
    --exclude out --exclude dist --exclude 'web/src/wasm/pkg' ./ "$H:src/$RD/" || exit 3
  echo "[remote.sh] running on $H: $*" >&2
  exec "${SSH[@]}" "$H" "export PATH=\$HOME/.cargo/bin:\$PATH CARGO_TARGET_DIR=\$HOME/cargo-target/spectrum-analyzer; cd $RDIR && $(printf '%q ' "$@")"
else
  [[ -n "$H" ]] && echo "[remote.sh] $H unreachable; running locally" >&2
  export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-/datanapps/cargo-target/spectrum-analyzer}"
  exec "$@"
fi
