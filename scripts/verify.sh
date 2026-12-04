#!/usr/bin/env bash
# Tiered verification gate. Usage: scripts/verify.sh [--quick|--full] [--only <pattern>]
# Tiers: smoke unit security (quick) | + integration system visual (default) | + perf stress fuzz (full)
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
# X-01: advisory until every surface's tests carry cap:<id> tags; set HERTZSCAPE_STRICT_SURFACES=1 to enforce.
if [[ -n "${HERTZSCAPE_STRICT_SURFACES:-}" ]]; then tier smoke-surfaces python3 scripts/check_surfaces.py; else python3 scripts/check_surfaces.py 2>&1 | tail -1; fi
# unit + security (Rust tests are tagged by test-file/module names)
tier unit cargo test --workspace --quiet
tier lint cargo clippy --workspace --quiet -- -D warnings
[[ -f web/package.json ]] && tier unit-web bash -c 'cd web && npm test --silent'
[[ "$MODE" == quick ]] && { [[ $FAIL == 0 ]] && echo "VERIFY: PASS ($MODE)" || echo "VERIFY: FAIL ($MODE)"; exit $FAIL; }

# integration / system / visual
[[ -x scripts/system.sh ]] && tier system scripts/system.sh
[[ -f web/package.json ]] && tier visual-web bash -c 'cd web && npm run -s e2e --if-present'
[[ -f electron/package.json ]] && tier system-electron bash -c 'cd electron && npm test --silent --if-present'

if [[ "$MODE" == full ]]; then
  tier perf cargo bench --workspace --quiet
  [[ -x scripts/stress.sh ]] && tier stress scripts/stress.sh
  [[ -x scripts/fuzz.sh ]] && tier fuzz scripts/fuzz.sh 60
  tier stress-sdr env SOAK_SECONDS="${SOAK_SECONDS:-600}" tests/stress/sdr_soak.sh
fi
[[ $FAIL == 0 ]] && echo "VERIFY: PASS ($MODE)" || echo "VERIFY: FAIL ($MODE)"
exit $FAIL
