#!/usr/bin/env python3
"""Write .tracker/plan.json for gantt-swarm-tracker from .tracker/tasks.json (idempotent)."""
import json, pathlib, datetime
root = pathlib.Path(__file__).resolve().parent.parent
tasks = json.loads((root / ".tracker/tasks.json").read_text())
st = json.loads((root / ".tracker/status.json").read_text())
WAVE = {"ORCH": 0, "T0": 0, "T1": 1, "T2": 1, "T3": 1, "T4": 1, "T5": 2, "T6": 2, "T7": 2, "T8": 2,
        "T9": 3, "T10": 3, "T11": 3, "T12": 4, "T13": 4, "T14": 5, "X01": 5, "G1": 6, "G2": 6, "TR1": 3, "TR2": 3}
ROLE = {"ORCH": "orchestrator", "T0": "tooling", "T1": "core", "T2": "core", "T3": "graphics", "T4": "core", "T5": "graphics",
        "T6": "web", "T7": "server", "T8": "web", "T9": "native", "T10": "desktop", "T11": "native",
        "T12": "qa", "T13": "core", "T14": "core", "X01": "qa", "G1": "core", "G2": "web", "TR1": "tooling", "TR2": "tooling"}
OWNS = {"T1": ["crates/sa-dsp"], "T2": ["crates/sa-proto"], "T3": ["crates/sa-shaders", "shaders"],
        "T4": ["crates/sa-ingest"], "T5": ["crates/sa-render"], "T6": ["crates/sa-wasm", "web/src/proto"],
        "T7": ["crates/sa-server", "apps/cli"], "T8": ["web/src"], "T9": ["apps/client"], "T10": ["electron"],
        "T11": ["apps/gpui"], "T0": ["crates/sa-core", "scripts"]}
iso = lambda ts: datetime.datetime.fromtimestamp(ts, datetime.timezone.utc).isoformat().replace("+00:00", "Z")
state = {t["id"]: t for t in st["tasks"]}
phases = []
names = ["Scaffold", "Wave 1 · core", "Wave 2 · render/web/server", "Wave 3 · native & desktop apps", "Wave 4 · integration & precision", "Wave 5 · zoom FFT"]
for w, name in enumerate(names):
    ids = [k for k, v in WAVE.items() if v == w]
    sts = [state.get(i, {}).get("state", "pending") for i in ids]
    starts = [state[i]["start"] for i in ids if i in state and state[i].get("start")]
    ends = [state[i]["end"] for i in ids if i in state and state[i].get("end")]
    status = "done" if sts and all(s == "done" for s in sts) else ("active" if any(s in ("running", "done") for s in sts) else "pending")
    ph = {"id": f"w{w}", "name": name, "status": status}
    if starts or ends: ph["startedAt"] = iso(min(starts or ends))
    if status == "done" and ends: ph["endedAt"] = iso(max(ends))
    phases.append(ph)
first = min([t["start"] or t["end"] for t in st["tasks"] if t.get("start") or t.get("end")])
plan = {
    "project": "Hertzscape · neon spectrum analyzer",
    "tagline": "Parallel agent build — Rust DSP core, wgpu/WGSL neon renderer, web · Iced · Electron · GPUI",
    "startedAt": iso(first),
    "targets": [["core", "Core"], ["web", "Web"], ["render", "Render"], ["security", "Security"]],
    "phases": phases,
    "agents": [{"id": t["id"], "name": f'{t["id"]} · {t["title"]}', "role": ROLE.get(t["id"], "core"),
                "model": "sonnet" if t.get("model") == "orchestrator" else t.get("model", "sonnet"),
                "phase": f'w{WAVE.get(t["id"], 4)}', "wave": WAVE.get(t["id"], 4), "desc": t["title"],
                "owns": OWNS.get(t["id"], [])} for t in tasks],
}
(root / ".tracker/plan.json").write_text(json.dumps(plan, indent=1) + "\n")
print(f"plan.json: {len(plan['agents'])} agents, {len(phases)} phases")
