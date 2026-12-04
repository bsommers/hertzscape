#!/usr/bin/env bash
# Start Hertzscape from a source checkout. Builds what the chosen front end needs, then runs it.
# For installed copies (scripts/install.sh) just run `hertzscape serve`, `hertzscape-client`, etc.
set -euo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
SOURCE_DEFAULT='gen:multitone?f=1000&fs=48000'

usage() {
  cat <<EOF
Usage: scripts/start.sh [COMMAND] [OPTIONS] [-- EXTRA_ARGS]

Commands:
  server    hub + bundled web viewer, opens the browser (default)
  dev       hub + Vite dev server for web/ (hot reload), opens the browser
  client    Iced native client
  gpui      GPUI native app
  desktop   Electron desktop app (spawns its own hub)
  help      show this help

Options:
  --source URI   source to open (default: $SOURCE_DEFAULT)
                 e.g. gen:sine?f=1000, file:path/to.wav, audio:default, rtl_tcp://host:1234
  --port N       hub port (default 7878)
  --connect      client/gpui: start a hub and attach to it instead of running the DSP in-process
  --debug        debug build (default: release)
  --no-open      do not open a browser
  --no-build     skip building (use what is already built)
  -h, --help     show this help

Anything after -- is passed to the program (e.g. -- --palette synthwave).
EOF
}

CMD=server
case "${1:-}" in
  server | dev | client | gpui | desktop) CMD=$1; shift ;;
  help | -h | --help) usage; exit 0 ;;
esac

SOURCE=$SOURCE_DEFAULT PORT=7878 PROFILE=release OPEN=1 BUILD=1 CONNECT=0 EXTRA=()
while (($#)); do
  case "$1" in
    --source) SOURCE=${2:?--source needs a URI}; shift 2 ;;
    --port) PORT=${2:?--port needs a number}; shift 2 ;;
    --connect) CONNECT=1; shift ;;
    --debug) PROFILE=debug; shift ;;
    --no-open) OPEN=0; shift ;;
    --no-build) BUILD=0; shift ;;
    -h | --help) usage; exit 0 ;;
    --) shift; EXTRA=("$@"); break ;;
    *) echo "start.sh: unknown option $1 (see --help)" >&2; exit 2 ;;
  esac
done
if ! [[ $PORT =~ ^[0-9]+$ ]] || ((PORT < 1 || PORT > 65535)); then echo "start.sh: bad --port $PORT" >&2; exit 2; fi

say() { printf '\033[36mhertzscape:\033[0m %s\n' "$*" >&2; }
need() { command -v "$1" >/dev/null || { echo "start.sh: '$1' not found. $2" >&2; exit 1; }; }

# Children we started, stopped on exit by PID (never by name).
PIDS=()
cleanup() {
  local pid
  for pid in "${PIDS[@]}"; do kill "$pid" 2>/dev/null || true; done
  for pid in "${PIDS[@]}"; do wait "$pid" 2>/dev/null || true; done
}
trap cleanup EXIT
trap 'exit 130' INT TERM

target_dir() {
  if [[ -n ${CARGO_TARGET_DIR:-} ]]; then echo "$CARGO_TARGET_DIR"; return; fi
  (cd "$ROOT" && cargo metadata --format-version 1 --no-deps) |
    python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])'
}

# build_bin PACKAGE -> prints the binary path
build_bin() {
  local pkg=$1 flag=()
  [[ $PROFILE == release ]] && flag=(--release)
  if ((BUILD)); then
    need cargo "Install Rust from https://rustup.rs"
    say "building $pkg ($PROFILE)"
    (cd "$ROOT" && cargo build -q "${flag[@]}" -p "$pkg") >&2
  fi
  local bin
  bin="$(target_dir)/$PROFILE/$pkg"
  [[ -x $bin ]] || { echo "start.sh: $bin not built (drop --no-build)" >&2; exit 1; }
  echo "$bin"
}

ensure_web() {
  if [[ -f $ROOT/web/dist/index.html ]] && ! ((BUILD)); then return; fi
  if [[ -f $ROOT/web/dist/index.html ]] && [[ -z $(find "$ROOT/web/src" "$ROOT/web/index.html" -newer "$ROOT/web/dist/index.html" -print -quit) ]]; then
    return
  fi
  need npm "Install Node.js 20+ to build the web viewer."
  [[ -d $ROOT/../graphics/lumagrid ]] || {
    echo "start.sh: the web viewer needs lumagrid checked out at $(cd "$ROOT/.." && pwd)/graphics/lumagrid" >&2
    echo "  git clone https://github.com/bsommers/lumagrid \"$(cd "$ROOT/.." && pwd)/graphics/lumagrid\"" >&2
    exit 1
  }
  [[ -d $ROOT/web/node_modules ]] || { say "installing web dependencies"; (cd "$ROOT/web" && npm ci) >&2; }
  say "building web viewer"
  (cd "$ROOT/web" && npm run -s build) >&2
}

port_free() { ! (exec 3<>"/dev/tcp/127.0.0.1/$1") 2>/dev/null; }

wait_for_port() {
  local i
  for ((i = 0; i < 100; i++)); do
    if ! port_free "$PORT"; then return 0; fi
    kill -0 "${PIDS[-1]}" 2>/dev/null || { echo "start.sh: the hub exited during startup" >&2; exit 1; }
    sleep 0.1
  done
  echo "start.sh: the hub did not open port $PORT within 10 s" >&2
  exit 1
}

open_url() {
  ((OPEN)) || { say "open $1"; return; }
  if command -v xdg-open >/dev/null; then xdg-open "$1" >/dev/null 2>&1 &
  elif command -v open >/dev/null; then open "$1"
  else say "open $1"; fi
}

# start_hub [extra serve args...]: hub in the background, waits until it listens
start_hub() {
  port_free "$PORT" || { echo "start.sh: port $PORT is in use (try --port N)" >&2; exit 1; }
  local cli
  cli=$(build_bin hertzscape)
  "$cli" serve --source "$SOURCE" --port "$PORT" "$@" &
  PIDS+=($!)
  wait_for_port
}

case $CMD in
  server)
    ensure_web
    start_hub --web-dir "$ROOT/web/dist" "${EXTRA[@]}"
    open_url "http://127.0.0.1:$PORT/"
    say "running; Ctrl-C to stop"
    wait "${PIDS[0]}"
    ;;
  dev)
    need npm "Install Node.js 20+."
    [[ -d $ROOT/web/node_modules ]] || { say "installing web dependencies"; (cd "$ROOT/web" && npm ci) >&2; }
    start_hub --cors http://localhost:5173 "${EXTRA[@]}"
    (cd "$ROOT/web" && exec npx vite --port 5173 --strictPort) &
    PIDS+=($!)
    sleep 2
    open_url "http://localhost:5173/?server=ws://127.0.0.1:$PORT/ws"
    say "dev server on :5173, hub on :$PORT; Ctrl-C to stop"
    wait -n "${PIDS[@]}"
    ;;
  client | gpui)
    pkg=hertzscape-client
    [[ $CMD == gpui ]] && pkg=hertzscape-gpui
    app=$(build_bin "$pkg")
    if ((CONNECT)); then
      start_hub
      "$app" --connect "ws://127.0.0.1:$PORT/ws" "${EXTRA[@]}"
    else
      "$app" --source "$SOURCE" "${EXTRA[@]}"
    fi
    ;;
  desktop)
    need npm "Install Node.js 20+."
    ensure_web
    export HERTZSCAPE_BIN
    HERTZSCAPE_BIN=$(build_bin hertzscape)
    export HERTZSCAPE_WEB_DIR=$ROOT/web/dist
    [[ -d $ROOT/electron/node_modules ]] || { say "installing Electron dependencies"; (cd "$ROOT/electron" && npm ci) >&2; }
    cd "$ROOT/electron"
    npm start -- "${EXTRA[@]}"
    ;;
esac
