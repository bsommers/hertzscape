#!/usr/bin/env bash
# Tiered verification gate. Usage: scripts/verify.sh [--quick|--full] [--only <pattern>]
# Tiers: smoke unit security (quick) | + integration system visual pages (default) | + perf stress fuzz (full)
set -uo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-/datanapps/cargo-target/spectrum-analyzer}"
MODE=default ONLY=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --quick) MODE=quick ;; --full) MODE=full ;;
    --only) ONLY="$2"; shift ;;
    *) echo "unknown arg $1" >&2; exit 2 ;;
  esac; shift
done
FAIL=0
tier() { # tier <name> <cmd...>
  local name=$1; shift
  if [[ -n "$ONLY" && "$name" != *"$ONLY"* ]]; then return; fi
  echo "── TIER $name: $*"
  if "$@"; then echo "TIER $name: PASS"; else echo "TIER $name: FAIL"; FAIL=1; fi
}
have() { command -v "$1" >/dev/null 2>&1; }

# smoke
tier smoke-fmt cargo fmt --all -- --check
tier smoke-build cargo build --workspace --quiet
have d2 && tier smoke-d2 bash -c 'for f in docs/diagrams/*.d2; do d2 "$f" "${f%.d2}.svg" >/dev/null 2>&1 || { echo "d2 failed: $f"; exit 1; }; done'
[[ -x scripts/check_generated.sh ]] && tier smoke-generated scripts/check_generated.sh
# X-01: every capability a surface claims in contracts/surfaces.md has a cap:<id>-tagged test.
tier smoke-surfaces python3 scripts/check_surfaces.py
# unit + security (Rust tests are tagged by test-file/module names)
tier unit cargo test --workspace --quiet
tier lint cargo clippy --workspace --quiet -- -D warnings
[[ -f web/package.json ]] && tier unit-web bash -c 'cd web && npm test --silent'
[[ -d electron/node_modules ]] && tier unit-electron-launch bash -c 'cd electron && npm run -s test:launch'
have shellcheck && tier lint-scripts shellcheck scripts/install.sh scripts/start.sh electron/scripts/setup-sandbox.sh electron/scripts/make-icons.sh
[[ "$MODE" == quick ]] && { [[ $FAIL == 0 ]] && echo "VERIFY: PASS ($MODE)" || echo "VERIFY: FAIL ($MODE)"; exit $FAIL; }

# integration / system / visual
[[ -x scripts/system.sh ]] && tier system scripts/system.sh
[[ -f web/package.json ]] && tier visual-web bash -c 'cd web && npm run -s e2e --if-present'
[[ -f electron/package.json ]] && tier system-electron bash -c 'cd electron && npm test --silent --if-present'
# GitHub Pages site (docs/): site.json, the docs/md mirror, counters and docs/demo match their sources,
# and docs/index.html has no broken relative links. Strict: runs (and fails without node) in default and full.
tier pages bash -c 'node scripts/build_pages.mjs --check && node scripts/check_pages_links.mjs'
# Headless browser smoke of the site and the Markdown viewer (needs `cd site && npm ci`).
[[ -d site/node_modules ]] && tier pages-smoke bash -c 'cd site && npm test --silent'
# Installer round trip: install CLI + web viewer into a throwaway prefix, doctor, uninstall, nothing left.
# The --service and --global paths are dry-run only (they would touch systemd and /usr/local).
tier system-install bash -c 'd=$(mktemp -d -p "$CARGO_TARGET_DIR") && scripts/install.sh --prefix "$d/p" >/dev/null 2>&1 \
  && "$d/p/bin/hertzscape" doctor --no-gpu --port 0 >/dev/null && scripts/install.sh --prefix "$d/p" --uninstall >/dev/null \
  && [ ! -e "$d/p" ] && scripts/install.sh --local --service --dry-run >/dev/null 2>&1 && rm -rf "$d"'

if [[ "$MODE" == full ]]; then
  tier perf cargo bench --workspace --quiet
  [[ -x scripts/stress.sh ]] && tier stress scripts/stress.sh
  [[ -x scripts/fuzz.sh ]] && tier fuzz scripts/fuzz.sh 60
  tier stress-sdr env SOAK_SECONDS="${SOAK_SECONDS:-600}" tests/stress/sdr_soak.sh
fi
[[ $FAIL == 0 ]] && echo "VERIFY: PASS ($MODE)" || echo "VERIFY: FAIL ($MODE)"
exit $FAIL
