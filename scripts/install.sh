#!/usr/bin/env bash
# Hertzscape installer: --local (default), --global, or --prefix DIR.
# Installs the `hertzscape` CLI (cargo install), the web viewer assets, and optionally the
# native GUI clients (with .desktop entries), a systemd service for the hub, or the Electron
# desktop packages.
# Idempotent; --uninstall removes only what the install manifest recorded.
set -euo pipefail

TOOL=hertzscape
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO="$(cd "$SCRIPT_DIR/.." && pwd)"

SCOPE=local
PREFIX=""
DRY_RUN=0
FORCE=0
UNINSTALL=0
WITH_WEB=1
WITH_CLIENT=0
WITH_GPUI=0
DESKTOP=0
FEATURES=""
NO_AUDIO=0
SERVICE=0

usage() {
  cat <<EOF
Usage: scripts/install.sh [scope] [components] [options]

Scopes (pick one; default --local):
  --local            \${XDG_BIN_HOME:-~/.local/bin} and \${XDG_DATA_HOME:-~/.local/share}/$TOOL
  --global           /usr/local/bin and /usr/local/share/$TOOL (needs write access;
                     this script never runs sudo itself)
  --prefix DIR       DIR/bin and DIR/share/$TOOL (DIR is resolved to an absolute path)

Components (the CLI is always installed):
  --no-web           Skip the web viewer assets (installed by default; built from web/
                     when web/dist is missing and npm is available)
  --no-audio         Build the CLI without live audio inputs (audio is on by default and
                     needs the ALSA headers on Linux: libasound2-dev / alsa-lib-devel)
  --features LIST    Extra cargo features for the CLI, e.g. sdr
  --service          Install a systemd service for the hub (hertzscape serve):
                     --local: user unit ~/.config/systemd/user/$TOOL.service
                     --global: system unit /etc/systemd/system/$TOOL.service
                     Settings: $TOOL.env (kept on uninstall). Not enabled
                     automatically; the installer prints the systemctl command.
  --with-client      Also install the Iced client (hertzscape-client) + .desktop entry
  --with-gpui        Also install the GPUI app (hertzscape-gpui) + .desktop entry
  --desktop          Build the Electron .deb/AppImage (npm run dist) and print how to
                     install them (not installed by this script)

Options:
  --dry-run          Print every action without changing anything
  --uninstall        Remove what the install manifest for this scope recorded
  --force            Overwrite files this installer did not create
  -h, --help         Show this help

Examples:
  scripts/install.sh                         # CLI + web viewer into ~/.local
  scripts/install.sh --with-client --service  # + Iced client + user service
  sudo scripts/install.sh --global --service  # system-wide, with a hardened system service
  scripts/install.sh --prefix "\$HOME/opt/$TOOL"
  scripts/install.sh --uninstall
EOF
}

die() { echo "install.sh: error: $*" >&2; exit 1; }
note() { echo "install.sh: $*" >&2; }

while [ $# -gt 0 ]; do
  case "$1" in
    --local) SCOPE=local ;;
    --global) SCOPE=global ;;
    --prefix)
      [ $# -ge 2 ] && [ -n "$2" ] || { echo "install.sh: error: --prefix needs a directory" >&2; exit 2; }
      SCOPE=prefix; PREFIX="$2"; shift ;;
    --prefix=*) SCOPE=prefix; PREFIX="${1#--prefix=}" ;;
    --no-web) WITH_WEB=0 ;;
    --features)
      [ $# -ge 2 ] || { echo "install.sh: error: --features needs a list" >&2; exit 2; }
      FEATURES="$2"; shift ;;
    --no-audio) NO_AUDIO=1 ;;
    --service) SERVICE=1 ;;
    --with-client) WITH_CLIENT=1 ;;
    --with-gpui) WITH_GPUI=1 ;;
    --desktop) DESKTOP=1 ;;
    --dry-run) DRY_RUN=1 ;;
    --uninstall) UNINSTALL=1 ;;
    --force) FORCE=1 ;;
    -h|--help) usage; exit 0 ;;
    *) echo "install.sh: error: unknown option '$1' (see --help)" >&2; exit 2 ;;
  esac
  shift
done

abs_path() {
  case "$1" in
    /*) p="$1" ;;
    *) p="$(pwd)/$1" ;;
  esac
  # Normalize ./ and trailing slashes without requiring the path to exist.
  p="$(printf '%s\n' "$p" | sed -e 's#/\./#/#g' -e 's#/\.$##' -e 's#//*#/#g' -e 's#\(.\)/$#\1#')"
  printf '%s\n' "$p"
}

case "$SCOPE" in
  local)
    BIN_DIR="$(abs_path "${XDG_BIN_HOME:-$HOME/.local/bin}")"
    DATA_HOME="$(abs_path "${XDG_DATA_HOME:-$HOME/.local/share}")" ;;
  global)
    BIN_DIR=/usr/local/bin
    DATA_HOME=/usr/local/share ;;
  prefix)
    P="$(abs_path "$PREFIX")"
    BIN_DIR="$P/bin"
    DATA_HOME="$P/share" ;;
esac
SHARE_DIR="$DATA_HOME/$TOOL"
APPS_DIR="$DATA_HOME/applications"
ICON_DIR="$DATA_HOME/icons/hicolor/scalable/apps"
MANIFEST="$SHARE_DIR/install-manifest.tsv"
case "$SCOPE" in
  local)
    CONFIG_HOME="$(abs_path "${XDG_CONFIG_HOME:-$HOME/.config}")"
    UNIT_DIR="$CONFIG_HOME/systemd/user"
    ENV_FILE="$CONFIG_HOME/$TOOL/$TOOL.env"
    SYSTEMCTL=(systemctl --user) ;;
  global)
    UNIT_DIR=/etc/systemd/system
    ENV_FILE="/etc/$TOOL/$TOOL.env"
    SYSTEMCTL=(systemctl) ;;
  prefix)
    UNIT_DIR="" ENV_FILE="" SYSTEMCTL=() ;;
esac
UNIT_FILE="${UNIT_DIR:+$UNIT_DIR/$TOOL.service}"
# cargo install --root R puts binaries in R/bin; when BIN_DIR is not "<R>/bin" (custom
# XDG_BIN_HOME), install into a private root and copy the binaries over.
if [ "$(basename "$BIN_DIR")" = bin ]; then
  CARGO_ROOT="$(dirname "$BIN_DIR")"; STAGED=0
else
  CARGO_ROOT="$SHARE_DIR/cargo-root"; STAGED=1
fi

run() {
  if [ "$DRY_RUN" -eq 1 ]; then
    printf '[dry-run]'; printf ' %q' "$@"; printf '\n'
  else
    "$@"
  fi
}

# ---- manifest -------------------------------------------------------------------------
# Tab-separated lines: f<TAB>file | d<TAB>dir we created | m<TAB>cargo metadata file we
# created | c<TAB>package<TAB>cargo-root.
OLD=()
if [ -f "$MANIFEST" ]; then
  while IFS= read -r line; do [ -n "$line" ] && OLD+=("$line"); done < "$MANIFEST"
fi
NEW=()
record() { local IFS=$'\t'; NEW+=("$*"); }
in_old() {
  local want="$1" l
  for l in "${OLD[@]+"${OLD[@]}"}"; do [ "$l" = "$want" ] && return 0; done
  return 1
}
managed_file() { in_old "f"$'\t'"$1"; }

# ---- uninstall ------------------------------------------------------------------------
uninstall() {
  if [ ! -f "$MANIFEST" ]; then
    note "nothing to uninstall: no manifest at $MANIFEST"
    return 0
  fi
  local t a b l
  # Services first: stop and disable them before their unit file goes away.
  for l in "${OLD[@]}"; do
    IFS=$'\t' read -r t a b <<<"$l"
    if [ "$t" = s ] && command -v systemctl >/dev/null 2>&1; then
      if [ "$b" = user ]; then run systemctl --user disable --now "$a" 2>/dev/null || true
      else run systemctl disable --now "$a" 2>/dev/null || true; fi
    fi
  done
  for l in "${OLD[@]}"; do
    IFS=$'\t' read -r t a b <<<"$l"
    if [ "$t" = c ] && command -v cargo >/dev/null 2>&1 && [ -f "$b/.crates.toml" ]; then
      if cargo install --list --root "$b" 2>/dev/null | grep -q "^$a v"; then
        run cargo uninstall --root "$b" "$a" || note "cargo uninstall $a failed; removing files directly"
      fi
    fi
  done
  for l in "${OLD[@]}"; do
    IFS=$'\t' read -r t a b <<<"$l"
    if [ "$t" = f ] && { [ -e "$a" ] || [ -L "$a" ]; }; then run rm -f "$a"; fi
  done
  # Cargo metadata we created goes only once no package is left in that root. Decide
  # before deleting: `cargo install --list` recreates an empty .crates.toml.
  local drop=() root
  for l in "${OLD[@]}"; do
    IFS=$'\t' read -r t a b <<<"$l"
    [ "$t" = m ] && [ -e "$a" ] || continue
    root="$(dirname "$a")"
    if [ "$DRY_RUN" -eq 1 ] || { command -v cargo >/dev/null 2>&1 \
      && [ -z "$(cargo install --list --root "$root" 2>/dev/null)" ]; }; then
      drop+=("$a")
    fi
  done
  for a in "${drop[@]+"${drop[@]}"}"; do run rm -f "$a"; done
  run rm -f "$MANIFEST"
  for l in "${OLD[@]}"; do
    IFS=$'\t' read -r t a b <<<"$l"
    if [ "$t" = s ] && command -v systemctl >/dev/null 2>&1; then
      if [ "$b" = user ]; then run systemctl --user daemon-reload 2>/dev/null || true
      else run systemctl daemon-reload 2>/dev/null || true; fi
      if [ -n "$ENV_FILE" ] && [ -f "$ENV_FILE" ]; then note "kept your service settings: $ENV_FILE"; fi
    fi
  done
  # Directories we created, deepest first, only when empty.
  for l in "${OLD[@]}"; do
    IFS=$'\t' read -r t a b <<<"$l"
    if [ "$t" = d ]; then printf '%s\t%s\n' "${#a}" "$a"; fi
  done | sort -rn | cut -f2- | while IFS= read -r a; do
    if [ -d "$a" ]; then run rmdir "$a" 2>/dev/null || true; fi
  done
  echo "Uninstalled $TOOL ($SCOPE scope: $BIN_DIR, $SHARE_DIR)"
}

# ---- preflight ------------------------------------------------------------------------
nearest_existing() {
  local p="$1"
  while [ ! -e "$p" ] && [ "$p" != / ]; do p="$(dirname "$p")"; done
  printf '%s\n' "$p"
}
check_writable() {
  local d e
  for d in "$@"; do
    e="$(nearest_existing "$d")"
    if [ ! -w "$e" ]; then
      if [ "$DRY_RUN" -eq 1 ]; then
        note "(dry-run) would fail: cannot write to $e"
      elif [ "$SCOPE" = global ]; then
        die "cannot write to $e. Use --local or --prefix DIR, or re-run as root yourself: sudo env \"PATH=\$PATH\" $0 --global"
      else
        die "cannot write to $e (choose another --prefix)"
      fi
    fi
  done
}

# mkdir -p that records every directory it creates.
declare -A DRY_DIRS=()
ensure_dir() {
  local d="$1" missing=()
  while [ ! -d "$d" ] && [ "$d" != / ] && [ -z "${DRY_DIRS[$d]:-}" ]; do
    missing+=("$d"); d="$(dirname "$d")"
  done
  local i
  for ((i = ${#missing[@]} - 1; i >= 0; i--)); do
    run mkdir "${missing[$i]}"
    [ "$DRY_RUN" -eq 1 ] && DRY_DIRS["${missing[$i]}"]=1
    record d "${missing[$i]}"
  done
}

refuse_clobber() {
  local f="$1"
  if { [ -e "$f" ] || [ -L "$f" ]; } && ! managed_file "$f" && [ "$FORCE" -eq 0 ]; then
    die "$f exists and was not installed by this script (re-run with --force to overwrite)"
  fi
}

write_file() { # path mode content
  local f="$1" mode="$2" content="$3"
  ensure_dir "$(dirname "$f")"
  if [ "$DRY_RUN" -eq 1 ]; then
    echo "[dry-run] write $f (mode $mode)"
  else
    printf '%s' "$content" > "$f.tmp.$$" && chmod "$mode" "$f.tmp.$$" && mv -f "$f.tmp.$$" "$f"
  fi
  record f "$f"
}

# ---- components -----------------------------------------------------------------------
cargo_install() { # package-dir package bin-name [features] [no-default-features: 0|1]
  local dir="$1" pkg="$2" exe="$3" feats="${4:-}" nodef="${5:-0}"
  local args=(install --path "$REPO/$dir" --root "$CARGO_ROOT" --locked)
  [ "$nodef" -eq 1 ] && args+=(--no-default-features)
  [ -n "$feats" ] && args+=(--features "$feats")
  [ "$FORCE" -eq 1 ] && args+=(--force)
  ensure_dir "$CARGO_ROOT/bin"
  local m
  for m in .crates.toml .crates2.json; do
    if [ ! -e "$CARGO_ROOT/$m" ] || in_old "m"$'\t'"$CARGO_ROOT/$m"; then record m "$CARGO_ROOT/$m"; fi
  done
  run cargo "${args[@]}"
  record c "$pkg" "$CARGO_ROOT"
  record f "$CARGO_ROOT/bin/$exe"
  if [ "$STAGED" -eq 1 ]; then
    ensure_dir "$BIN_DIR"
    run install -m 0755 "$CARGO_ROOT/bin/$exe" "$BIN_DIR/$exe"
    record f "$BIN_DIR/$exe"
  fi
}

ensure_web_dist() { # returns 1 when web/dist cannot be produced
  [ -f "$REPO/web/dist/index.html" ] && return 0
  if ! command -v npm >/dev/null 2>&1; then
    note "skipping web viewer: web/dist is not built and npm is not installed (install Node.js, then: cd web && npm ci && npm run build)"
    return 1
  fi
  if [ ! -d "$REPO/web/src/wasm/pkg" ]; then
    if command -v wasm-pack >/dev/null 2>&1; then
      run bash "$REPO/scripts/build_wasm.sh"
    else
      note "skipping web viewer: web/src/wasm/pkg is missing and wasm-pack is not installed (cargo install wasm-pack, then re-run)"
      return 1
    fi
  fi
  [ -d "$REPO/web/node_modules" ] || run npm --prefix "$REPO/web" ci
  run npm --prefix "$REPO/web" run build
  [ "$DRY_RUN" -eq 1 ] || [ -f "$REPO/web/dist/index.html" ] || { note "web build produced no index.html; skipping viewer"; return 1; }
}

install_web() {
  local dest="$SHARE_DIR/web"
  if [ -e "$dest" ] && ! managed_file "$dest/index.html" && [ "$FORCE" -eq 0 ]; then
    die "$dest exists and was not installed by this script (re-run with --force to overwrite)"
  fi
  ensure_web_dist || return 0
  ensure_dir "$SHARE_DIR"
  # Replace the previous copy: drop its manifest entries, then copy fresh.
  local kept=() l
  for l in "${OLD[@]+"${OLD[@]}"}"; do
    case "$l" in *$'\t'"$dest"|*$'\t'"$dest"/*) ;; *) kept+=("$l") ;; esac
  done
  OLD=("${kept[@]+"${kept[@]}"}")
  [ -e "$dest" ] && run rm -rf "$dest"
  run cp -R "$REPO/web/dist" "$dest"
  record d "$dest"
  if [ "$DRY_RUN" -eq 0 ]; then
    local p
    while IFS= read -r p; do record d "$p"; done < <(find "$dest" -mindepth 1 -type d)
    while IFS= read -r p; do record f "$p"; done < <(find "$dest" -type f)
  else
    record f "$dest/index.html"
  fi
}

icon_src() {
  if [ -f "$REPO/docs/assets/icon.svg" ]; then echo "$REPO/docs/assets/icon.svg"
  else echo "$REPO/packaging/linux/hertzscape.svg"; fi
}

install_icon() {
  local f="$ICON_DIR/$TOOL.svg"
  refuse_clobber "$f"
  ensure_dir "$ICON_DIR"
  run install -m 0644 "$(icon_src)" "$f"
  record f "$f"
}

install_desktop_entry() { # id name comment exe
  local id="$1" name="$2" comment="$3" exe="$4"
  local f="$APPS_DIR/$id.desktop"
  refuse_clobber "$f"
  write_file "$f" 0644 "[Desktop Entry]
Type=Application
Name=$name
Comment=$comment
Exec=$exe
Icon=$ICON_DIR/$TOOL.svg
Terminal=false
Categories=Science;DataVisualization;
Keywords=spectrum;fft;analyzer;audio;sdr;
"
}

install_service() {
  local unit="$UNIT_FILE" web="$SHARE_DIR/web" mode=user hardening wanted
  refuse_clobber "$unit"
  if [ "$SCOPE" = global ]; then
    mode=system
    wanted=multi-user.target
    # A throwaway user per start, read-only system, no home access. Audio needs /dev/snd
    # (the audio group); recordings can go to the state dir (/var/lib/hertzscape).
    hardening="DynamicUser=yes
SupplementaryGroups=audio
StateDirectory=$TOOL
WorkingDirectory=/var/lib/$TOOL
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectKernelLogs=yes
ProtectControlGroups=yes
ProtectClock=yes
ProtectHostname=yes
RestrictNamespaces=yes
RestrictSUIDSGID=yes
LockPersonality=yes
RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6 AF_NETLINK
SystemCallArchitectures=native
UMask=0077"
  else
    wanted=default.target
    # User services run in your session, so PipeWire/PulseAudio audio works. Namespace-based
    # sandboxing is left out: it needs user namespaces, which Ubuntu restricts.
    hardening="NoNewPrivileges=yes
UMask=0077"
  fi
  write_file "$unit" 0644 "# Installed by hertzscape scripts/install.sh; settings live in $ENV_FILE
[Unit]
Description=Hertzscape spectrum analyzer hub (WebSocket + REST + web viewer)
Documentation=https://github.com/bsommers/hertzscape
After=network.target sound.target

[Service]
Type=simple
EnvironmentFile=-$ENV_FILE
Environment=HERTZSCAPE_WEB_DIR=$web
ExecStart=$BIN_DIR/$TOOL serve \$HERTZSCAPE_ARGS
Restart=on-failure
RestartSec=2
$hardening

[Install]
WantedBy=$wanted
"
  record s "$TOOL.service" "$mode"
  # Settings: written once, never overwritten, kept on uninstall (they are yours).
  if [ ! -e "$ENV_FILE" ]; then
    local rec=""
    if [ "$SCOPE" = global ]; then rec=" --record-dir /var/lib/$TOOL"; fi
    ensure_dir "$(dirname "$ENV_FILE")"
    if [ "$DRY_RUN" -eq 1 ]; then
      echo "[dry-run] write $ENV_FILE (mode 0600)"
    else
      (umask 077 && cat > "$ENV_FILE" <<ENV
# Hertzscape hub service settings, read by $TOOL.service. Edit, then:
#   ${SYSTEMCTL[*]} restart $TOOL
# Arguments for "hertzscape serve" (see: hertzscape serve --help). Examples:
#   --source audio:default                 live input from the default audio device
#   --source rtl_tcp://127.0.0.1:1234      an rtl_tcp SDR server
HERTZSCAPE_ARGS=--source gen:multitone?f=1000&fs=48000 --port 7878$rec
# A non-loopback bind (--bind 0.0.0.0) requires a token; clients then send it.
#HERTZSCAPE_TOKEN=change-me
ENV
      )
    fi
  fi
  if command -v systemctl >/dev/null 2>&1 && [ "$DRY_RUN" -eq 0 ]; then
    "${SYSTEMCTL[@]}" daemon-reload 2>/dev/null || note "systemctl daemon-reload failed; run it yourself"
  fi
}

build_desktop() {
  command -v npm >/dev/null 2>&1 || die "--desktop needs npm (Node.js) to run electron-builder"
  export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$REPO/target}"
  run cargo build --release --locked -p hertzscape --manifest-path "$REPO/Cargo.toml"
  ensure_web_dist || die "--desktop needs the built web viewer (web/dist)"
  [ -d "$REPO/electron/node_modules" ] || run npm --prefix "$REPO/electron" ci
  run npm --prefix "$REPO/electron" run dist
  [ "$DRY_RUN" -eq 1 ] && return 0
  local f found=0
  echo "Desktop packages (not installed; run the command yourself):" >&2
  for f in "$REPO"/electron/release/*.deb "$REPO"/electron/release/*.AppImage; do
    [ -f "$f" ] || continue
    found=1
    echo "  $f ($(du -h "$f" | cut -f1))" >&2
  done
  [ "$found" -eq 1 ] || die "electron-builder produced no .deb/.AppImage in $REPO/electron/release"
  for f in "$REPO"/electron/release/*.deb; do
    [ -f "$f" ] && echo "  install: sudo apt install '$f'" >&2
  done
  echo "  AppImage: chmod +x the file and run it. On hosts with kernel.apparmor_restrict_unprivileged_userns=1 it cannot start its sandbox (an AppImage cannot carry a setuid chrome-sandbox); prefer the .deb there." >&2
}

# ---- main -----------------------------------------------------------------------------
if [ "$UNINSTALL" -eq 1 ]; then
  [ "$DRY_RUN" -eq 1 ] || check_writable "$SHARE_DIR"
  uninstall
  exit 0
fi

if ! command -v cargo >/dev/null 2>&1; then
  if [ "$DRY_RUN" -eq 1 ]; then note "(dry-run) cargo not found; a real install needs it (https://rustup.rs)"
  else die "cargo not found: install Rust from https://rustup.rs, then re-run"; fi
fi
check_writable "$BIN_DIR" "$SHARE_DIR" "$CARGO_ROOT"
[ "$WITH_CLIENT" -eq 1 ] || [ "$WITH_GPUI" -eq 1 ] && check_writable "$APPS_DIR" "$ICON_DIR"

if [ "$SERVICE" -eq 1 ]; then
  [ "$SCOPE" != prefix ] || die "--service needs --local or --global (a --prefix install has no systemd unit dir)"
  [ "$(uname -s)" = Linux ] || die "--service needs Linux with systemd"
  command -v systemctl >/dev/null 2>&1 || note "systemctl not found: the unit is installed but nothing reloads systemd"
  check_writable "$UNIT_DIR" "$(dirname "$ENV_FILE")"
fi

# Live audio (cpal/ALSA) is on by default; check the headers before a long build fails.
if [ "$NO_AUDIO" -eq 0 ] && [ "$(uname -s)" = Linux ] && command -v pkg-config >/dev/null 2>&1 \
  && ! pkg-config --exists alsa; then
  msg="live audio needs the ALSA development headers (Debian/Ubuntu: sudo apt install libasound2-dev; Fedora: sudo dnf install alsa-lib-devel), or re-run with --no-audio"
  if [ "$DRY_RUN" -eq 1 ]; then note "(dry-run) would fail: $msg"; else die "$msg"; fi
fi

# GPUI links against libxkbcommon-x11 on Linux; fail before installing anything.
if [ "$WITH_GPUI" -eq 1 ] && [ "$(uname -s)" = Linux ] && command -v pkg-config >/dev/null 2>&1 \
  && ! pkg-config --exists xkbcommon-x11; then
  msg="--with-gpui needs the xkbcommon-x11 development library (Debian/Ubuntu: sudo apt install libxkbcommon-x11-dev; Fedora: sudo dnf install libxkbcommon-x11-devel)"
  if [ "$DRY_RUN" -eq 1 ]; then note "(dry-run) would fail: $msg"; else die "$msg"; fi
fi

[ "$DRY_RUN" -eq 1 ] && note "dry run: nothing will be changed"
note "installing $TOOL ($SCOPE scope) -> $BIN_DIR, $SHARE_DIR"

refuse_clobber "$CARGO_ROOT/bin/$TOOL"
[ "$STAGED" -eq 1 ] && refuse_clobber "$BIN_DIR/$TOOL"
[ "$WITH_CLIENT" -eq 1 ] && refuse_clobber "$CARGO_ROOT/bin/hertzscape-client"
[ "$WITH_GPUI" -eq 1 ] && refuse_clobber "$CARGO_ROOT/bin/hertzscape-gpui"

# Merge with the previous manifest (keeps components installed by earlier runs). Also runs
# on failure, so a half-finished install can still be uninstalled.
write_manifest() {
  if [ "$DRY_RUN" -eq 1 ]; then
    echo "[dry-run] write manifest $MANIFEST (${#NEW[@]} entries)"
  elif [ -d "$SHARE_DIR" ] && [ "${#NEW[@]}" -gt 0 ]; then
    { printf '%s\n' "${OLD[@]+"${OLD[@]}"}" "${NEW[@]}" | awk 'NF && !seen[$0]++'; } > "$MANIFEST.tmp.$$"
    mv -f "$MANIFEST.tmp.$$" "$MANIFEST"
  fi
}
on_exit() {
  local rc=$?
  write_manifest
  [ "$rc" -eq 0 ] || note "install failed (exit $rc); partial install recorded in $MANIFEST (remove with --uninstall)"
}
trap on_exit EXIT

ensure_dir "$SHARE_DIR"
if [ "$NO_AUDIO" -eq 1 ]; then
  cargo_install apps/cli hertzscape "$TOOL" "render${FEATURES:+,$FEATURES}" 1
else
  cargo_install apps/cli hertzscape "$TOOL" "$FEATURES"
fi
[ "$WITH_WEB" -eq 1 ] && install_web
if [ "$WITH_CLIENT" -eq 1 ] || [ "$WITH_GPUI" -eq 1 ]; then install_icon; fi
if [ "$WITH_CLIENT" -eq 1 ]; then
  cargo_install apps/client hertzscape-client hertzscape-client
  install_desktop_entry hertzscape-client "Hertzscape (native)" "Neon spectrum analyzer (Iced client)" "$BIN_DIR/hertzscape-client"
fi
if [ "$WITH_GPUI" -eq 1 ]; then
  cargo_install apps/gpui hertzscape-gpui hertzscape-gpui
  install_desktop_entry hertzscape-gpui "Hertzscape (GPUI)" "Neon spectrum analyzer (GPUI app)" "$BIN_DIR/hertzscape-gpui"
fi

[ "$SERVICE" -eq 1 ] && install_service

write_manifest
trap - EXIT

[ "$DESKTOP" -eq 1 ] && build_desktop

echo "Installed $TOOL to $BIN_DIR ($SCOPE scope; manifest $MANIFEST)"
case ":$PATH:" in
  *":$BIN_DIR:"*) ;;
  *) echo "Note: $BIN_DIR is not on your PATH. Add it:" >&2
     echo "  export PATH=\"$BIN_DIR:\$PATH\"" >&2 ;;
esac
cat >&2 <<EOF
Next steps:
  1. $BIN_DIR/$TOOL doctor    # check viewer, audio, GPU, port, sandbox
  2. $BIN_DIR/$TOOL serve --source 'gen:sine?f=1000'    # then open http://127.0.0.1:7878/
  3. $BIN_DIR/$TOOL --help
EOF
if [ "$SERVICE" -eq 1 ]; then
  sc="${SYSTEMCTL[*]}"
  if [ "$SCOPE" = global ] && [ "$(id -u)" -ne 0 ]; then sc="sudo $sc"; fi
  jc="journalctl"
  [ "$SCOPE" = local ] && jc="journalctl --user"
  cat >&2 <<EOF
Service ($UNIT_FILE):
  settings:                     $ENV_FILE
  start now and at login/boot:  $sc enable --now $TOOL
  status / logs:                $sc status $TOOL ; $jc -u $TOOL -f
EOF
  if [ "$SCOPE" = local ]; then echo "  keep it running after logout: loginctl enable-linger \$USER" >&2; fi
fi
