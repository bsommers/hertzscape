#!/usr/bin/env python3
"""Mirror build-tracker .tracker/status.json log into gantt-swarm-tracker .tracker/events/*.jsonl.
Backfills history on first run, then polls. Idempotent: remembers how many log entries it mirrored.
Usage: scripts/gantt_bridge.py [--once] [--interval 2]"""
import json, pathlib, time, sys, datetime, subprocess
root = pathlib.Path(__file__).resolve().parent.parent
T = root / ".tracker"; ev = T / "events"; ev.mkdir(exist_ok=True)
cursor_f = T / "bridge.cursor"
iso = lambda ts: datetime.datetime.fromtimestamp(ts, datetime.timezone.utc).isoformat().replace("+00:00", "Z")
MAP = {"running": "progress", "done": "done", "failed": "failed", "pending": "note"}
def sync():
    st = json.loads((T / "status.json").read_text())
    n = int(cursor_f.read_text()) if cursor_f.exists() else 0
    log = st.get("log", [])
    if n >= len(log): return False
    seen = {}
    for p in ev.glob("*.jsonl"):
        seen[p.stem] = any(json.loads(l).get("state") == "start" for l in p.read_text().splitlines() if l.strip())
    for ts, tid, state, note in log[n:]:
        s = MAP.get(state, "note")
        if state == "running" and not seen.get(tid): s = "start"; seen[tid] = True
        if state == "done" and not seen.get(tid):  # done with no start (e.g. T0): synthesize a start
            with open(ev / f"{tid}.jsonl", "a") as f: f.write(json.dumps({"t": iso(ts - 60), "agent": tid, "state": "start", "pct": 0, "msg": "start"}) + "\n")
            seen[tid] = True
        e = {"t": iso(ts), "agent": tid, "state": s, "msg": note or state}
        if s == "done": e["pct"] = 100
        if s == "start": e["pct"] = 0
        with open(ev / f"{tid}.jsonl", "a") as f: f.write(json.dumps(e) + "\n")
    cursor_f.write_text(str(len(log)))
    subprocess.run([sys.executable, str(root / "scripts/gantt_plan.py")], stdout=subprocess.DEVNULL)  # refresh phase status
    return True
if __name__ == "__main__":
    once = "--once" in sys.argv
    iv = float(sys.argv[sys.argv.index("--interval") + 1]) if "--interval" in sys.argv else 2.0
    while True:
        try: sync()
        except Exception as e: print("bridge:", e, file=sys.stderr)
        if once: break
        time.sleep(iv)
