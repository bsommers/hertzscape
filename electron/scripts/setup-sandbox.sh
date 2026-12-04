#!/usr/bin/env bash
# One-time fix so the dev Electron binary can use Chromium's sandbox on Ubuntu 23.10+,
# where AppArmor restricts unprivileged user namespaces. Installs an AppArmor profile that
# grants `userns` to this checkout's Electron binary only (the same approach Ubuntu uses for
# Chrome). Needs sudo. Re-run after moving the checkout. Remove with --uninstall.
set -euo pipefail
NAME=hertzscape-electron-dev
DEST=/etc/apparmor.d/$NAME
cd "$(dirname "$0")/.."

if [[ "${1:-}" == "--uninstall" ]]; then
  if [[ -f $DEST ]]; then
    sudo apparmor_parser -R "$DEST" 2>/dev/null || true
    sudo rm -f "$DEST"
    echo "Removed $DEST"
  else
    echo "Nothing to remove ($DEST not present)"
  fi
  exit 0
fi

[[ "$(uname -s)" == Linux ]] || { echo "Only needed on Linux."; exit 0; }
if [[ "$(cat /proc/sys/kernel/apparmor_restrict_unprivileged_userns 2>/dev/null || echo 0)" != 1 ]]; then
  echo "User namespaces are not restricted by AppArmor here; nothing to do."
  exit 0
fi
command -v apparmor_parser >/dev/null || { echo "apparmor_parser not found (package apparmor)." >&2; exit 1; }

BIN=$(node -e 'process.stdout.write(require("fs").realpathSync(require("electron")))')
[[ -x "$BIN" ]] || { echo "Electron binary not found; run npm install first." >&2; exit 1; }
case "$BIN" in *[[:space:]\"]*) echo "Electron path contains spaces or quotes, which this profile does not support: $BIN" >&2; exit 1;; esac

PROFILE="abi <abi/4.0>,
include <tunables/global>

profile $NAME $BIN flags=(unconfined) {
  userns,

  include if exists <local/$NAME>
}
"
echo "Installing AppArmor profile $DEST for:"
echo "  $BIN"
printf '%s' "$PROFILE" | sudo tee "$DEST" >/dev/null
sudo apparmor_parser -r "$DEST"
echo "Done. Next: npm start"
