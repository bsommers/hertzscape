#!/usr/bin/env python3
"""Collect per-agent token usage from Claude Code transcripts into the gantt tracker.

Reads ONLY numeric usage fields (+ model, timestamp, message id) from each transcript; never message content.
Inputs : .tracker/agents.map.json  {"T1": "/path/to/transcript.jsonl", ...}   (local only, gitignored)
Outputs: .tracker/tokens/<id>.json         totals per agent (gantt-swarm-tracker manual-token format + cacheWrite)
         .tracker/token-timeline.jsonl     one line per API message: {t, agent, in, cacheWrite, cacheRead, out, model}
Usage  : scripts/token_collector.py [--once] [--interval 5]
"""
import json, sys, time, pathlib
root = pathlib.Path(__file__).resolve().parent.parent
T = root / ".tracker"; TOK = T / "tokens"; TOK.mkdir(parents=True, exist_ok=True)
_cache = {}  # path -> (size, mtime, msgs)

def parse(path: pathlib.Path):
    st = path.stat()
    c = _cache.get(path)
    if c and c[0] == st.st_size and c[1] == st.st_mtime: return c[2]
    msgs = {}  # message id -> record (last occurrence wins: split blocks repeat usage)
    with open(path, errors="replace") as f:
        for line in f:
            try: e = json.loads(line)
            except Exception: continue
            m = e.get("message") if isinstance(e, dict) else None
            if not isinstance(m, dict): continue
            u = m.get("usage")
            if not isinstance(u, dict): continue
            mid = m.get("id") or e.get("uuid")
            n = lambda k: int(u.get(k) or 0) if isinstance(u.get(k), (int, float)) else 0
            msgs[mid] = {"t": e.get("timestamp"), "in": n("input_tokens"), "cacheWrite": n("cache_creation_input_tokens"),
                         "cacheRead": n("cache_read_input_tokens"), "out": n("output_tokens"), "model": m.get("model") or ""}
    out = sorted((r for r in msgs.values() if r["t"]), key=lambda r: r["t"])
    _cache[path] = (st.st_size, st.st_mtime, out)
    return out

def sync():
    mp = T / "agents.map.json"
    if not mp.exists(): return
    amap = json.loads(mp.read_text())
    timeline = []
    for agent, p in amap.items():
        path = pathlib.Path(p)
        if not path.exists(): continue
        recs = parse(path)
        if not recs: continue
        tot = {k: sum(r[k] for r in recs) for k in ("in", "cacheWrite", "cacheRead", "out")}
        ctx = [r["in"] + r["cacheWrite"] + r["cacheRead"] for r in recs]
        model = next((r["model"] for r in reversed(recs) if r["model"] and not r["model"].startswith("<")), "")
        doc = {"agent": agent, "input": tot["in"] + tot["cacheWrite"], "cacheWrite": tot["cacheWrite"],
               "cacheRead": tot["cacheRead"], "output": tot["out"], "turns": len(recs),
               "contextUsed": ctx[-1], "contextPeak": max(ctx), "model": model,
               "firstT": recs[0]["t"], "lastT": recs[-1]["t"]}
        tmp = TOK / f".{agent}.json.tmp"; tmp.write_text(json.dumps(doc)); tmp.replace(TOK / f"{agent}.json")
        timeline += [dict(r, agent=agent) for r in recs]
    timeline.sort(key=lambda r: r["t"])
    tmp = T / ".token-timeline.tmp"
    tmp.write_text("".join(json.dumps(r) + "\n" for r in timeline)); tmp.replace(T / "token-timeline.jsonl")

if __name__ == "__main__":
    once = "--once" in sys.argv
    iv = float(sys.argv[sys.argv.index("--interval") + 1]) if "--interval" in sys.argv else 5.0
    while True:
        try: sync()
        except Exception as ex: print("token_collector:", ex, file=sys.stderr)
        if once: break
        time.sleep(iv)
