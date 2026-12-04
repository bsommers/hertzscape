#!/usr/bin/env bash
# T-01: rtl_tcp replay soak. Replays a deterministic recorded-style cu8 capture over a local TCP
# socket in the rtl_tcp protocol at 2.4 MS/s into `hertzscape serve --source rtl_tcp:…`, and samples
# the server's RSS and /api/status stats over the run.
#
# Pass (after warmup):
#   * dropped_blocks stays 0 (server-side analyzer stats)
#   * replayer dropped 0 samples (its 0.5 s "dongle buffer" never overflowed, i.e. the server kept up)
#   * RSS stays within ±RSS_TOL_PCT (5) % of the RSS at the end of warmup
#   * frames_out keeps advancing (the source is alive the whole run)
#
# Env: SOAK_SECONDS (600), WARMUP_SECONDS (max(10, SOAK/10)), SAMPLE_SECONDS (5), RSS_TOL_PCT (5),
#      HERTZSCAPE_BIN (default $CARGO_TARGET_DIR/debug/hertzscape; built if missing), SOAK_DIR.
# Output: a per-sample table and a summary line `T-01: PASS|FAIL …`; exit 0 on pass.
set -euo pipefail
cd "$(dirname "$0")/../.."

export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-/datanapps/cargo-target/spectrum-analyzer}"
SOAK_SECONDS=${SOAK_SECONDS:-600}
WARMUP_SECONDS=${WARMUP_SECONDS:-$(( SOAK_SECONDS / 10 > 10 ? SOAK_SECONDS / 10 : 10 ))}
SAMPLE_SECONDS=${SAMPLE_SECONDS:-5}
RSS_TOL_PCT=${RSS_TOL_PCT:-5}
RATE=2400000
BIN=${HERTZSCAPE_BIN:-$CARGO_TARGET_DIR/debug/hertzscape}
BASE=${TMPDIR:-/datanapps/claude-tmp}
[[ "$BASE" == /tmp* ]] && BASE=/datanapps/claude-tmp
SOAK_DIR=${SOAK_DIR:-$(mkdir -p "$BASE" && mktemp -d "$BASE/hertzscape-soak.XXXXXX")}
FIXTURE="$SOAK_DIR/rtl-2400000-4s.cu8"

[[ -x "$BIN" ]] || cargo build -q -p hertzscape
command -v curl >/dev/null || { echo "T-01: curl required" >&2; exit 2; }

REPLAY_PID="" SERVER_PID=""
cleanup() {
  for p in $SERVER_PID $REPLAY_PID; do kill "$p" 2>/dev/null || true; done
  for p in $SERVER_PID $REPLAY_PID; do wait "$p" 2>/dev/null || true; done
  rm -f "$FIXTURE"
}
trap cleanup EXIT INT TERM

python3 tests/stress/make_rtl_fixture.py make --seconds 4 --out "$FIXTURE" >/dev/null
python3 tests/stress/make_rtl_fixture.py serve "$FIXTURE" --rate $RATE --buffer-s 0.5 \
  --port-file "$SOAK_DIR/replay.port" --stats "$SOAK_DIR/replay.json" 2>"$SOAK_DIR/replay.log" &
REPLAY_PID=$!
for _ in $(seq 50); do [[ -s "$SOAK_DIR/replay.port" ]] && break; sleep 0.1; done
RPORT=$(cat "$SOAK_DIR/replay.port")
HPORT=$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')

env -u HERTZSCAPE_TOKEN "$BIN" serve --port "$HPORT" \
  --source "rtl_tcp:127.0.0.1:$RPORT?fs=$RATE&fc=100000000&gain=auto&timeout_ms=2000" \
  >"$SOAK_DIR/server.log" 2>&1 &
SERVER_PID=$!
for _ in $(seq 100); do curl -fsS "http://127.0.0.1:$HPORT/healthz" >/dev/null 2>&1 && break; sleep 0.1; done

echo "T-01: soak ${SOAK_SECONDS}s (warmup ${WARMUP_SECONDS}s, sample ${SAMPLE_SECONDS}s) rtl_tcp replay at $RATE S/s; logs in $SOAK_DIR"
printf '%6s %10s %8s %10s %8s %12s %10s %s\n' t_s rss_kib state frames_out dropped replay_drop backlog_s peak_hz  # peak expected at fc+100 kHz = 100100000
SAMPLES="$SOAK_DIR/samples.tsv"
: >"$SAMPLES"
start=$(date +%s)
while :; do
  sleep "$SAMPLE_SECONDS"
  t=$(( $(date +%s) - start ))
  kill -0 "$SERVER_PID" 2>/dev/null || { echo "T-01: server exited early"; cat "$SOAK_DIR/server.log"; exit 1; }
  rss=$(awk '/^VmRSS:/{print $2}' "/proc/$SERVER_PID/status")
  status=$(curl -fsS "http://127.0.0.1:$HPORT/api/status" || echo '{}')
  snap=$(curl -fsS "http://127.0.0.1:$HPORT/api/snapshot?stream=0" 2>/dev/null || echo '{}')
  line=$(python3 - "$SOAK_DIR/replay.json" "$status" "$snap" <<'EOF'
import json, sys
try: r = json.load(open(sys.argv[1]))
except Exception: r = {}
s = json.loads(sys.argv[2] or "{}")
src = (s.get("sources") or [{}])[0]
st = src.get("stats") or {}
peak = ""
try:
    fr = json.loads(sys.argv[3])["frames"]
    f = next(x for x in fr if x.get("kind") == "power_db")
    d = f["data"]; i = max(range(len(d)), key=d.__getitem__)
    peak = f"{f['f_start_hz'] + i * f['f_step_hz']:.0f}"
except Exception: pass
print(src.get("state", "?"), st.get("frames_out", -1), st.get("dropped_blocks", -1),
      r.get("dropped_samples", -1), f"{r.get('max_backlog_s', -1):.3f}", peak)
EOF
)
  read -r state frames dropped rdrop backlog peak <<<"$line"
  printf '%6s %10s %8s %10s %8s %12s %10s %s\n' "$t" "$rss" "$state" "$frames" "$dropped" "$rdrop" "$backlog" "$peak"
  printf '%s\t%s\t%s\t%s\t%s\t%s\n' "$t" "$rss" "$state" "$frames" "$dropped" "$rdrop" >>"$SAMPLES"
  (( t >= SOAK_SECONDS )) && break
done

python3 - "$SAMPLES" "$WARMUP_SECONDS" "$RSS_TOL_PCT" "$SOAK_DIR/replay.json" <<'EOF'
import json, sys
rows = [l.split("\t") for l in open(sys.argv[1]).read().splitlines() if l]
warm, tol = int(sys.argv[2]), float(sys.argv[3])
rep = json.load(open(sys.argv[4]))
post = [r for r in rows if int(r[0]) >= warm]
fail = []
if len(post) < 2:
    fail.append("too few samples after warmup")
else:
    ref = int(post[0][1])
    rss = [int(r[1]) for r in post]
    lo, hi = min(rss), max(rss)
    dev = max(abs(lo - ref), abs(hi - ref)) / ref * 100
    d0, d1 = int(post[0][4]), int(post[-1][4])
    r0, r1 = int(post[0][5]), int(post[-1][5])
    f0, f1 = int(post[0][3]), int(post[-1][3])
    dt = int(post[-1][0]) - int(post[0][0])
    states = sorted({r[2] for r in post})
    if d1 != d0 or d1 != 0: fail.append(f"dropped_blocks {d0}->{d1}")
    if r1 != r0: fail.append(f"replayer dropped {r1 - r0} samples after warmup")
    if dev > tol: fail.append(f"RSS deviation {dev:.2f}% > {tol}%")
    if f1 <= f0: fail.append("frames_out stalled")
    if states != ["running"]: fail.append(f"source states {states}")
    rate = (f1 - f0) / dt if dt else 0
    print(f"T-01: {'PASS' if not fail else 'FAIL'} samples={len(post)} after {warm}s warmup; "
          f"RSS ref={ref} KiB min={lo} max={hi} dev={dev:.2f}% (tol {tol}%); dropped_blocks={d1}; "
          f"replayer dropped={r1} total ({r1 - r0} after warmup), max backlog {rep.get('max_backlog_s', 0):.3f}s; "
          f"frames_out {f0}->{f1} ({rate:.1f}/s); sent {rep.get('sent_bytes', 0) / 2 / 1e6:.1f} MS; "
          f"rtl cmds={rep.get('commands')}")
for f in fail:
    print("T-01: FAIL", f)
sys.exit(1 if fail else 0)
EOF
