#!/usr/bin/env python3
"""Add or retitle build-tracker tasks without resetting progress.
Usage: scripts/tracker_add.py <id> "<title>" [model]   (retitles if id exists)
Reuses track.py's lock + atomic_write so concurrent agents stay safe."""
import json, sys, time, pathlib, importlib.util
TRACK = pathlib.Path.home() / "src/tools/build-tracker/track.py"
spec = importlib.util.spec_from_file_location("track", TRACK); track = importlib.util.module_from_spec(spec); spec.loader.exec_module(track)
d = pathlib.Path(__file__).resolve().parent.parent / ".tracker"
tid, title = sys.argv[1], sys.argv[2]; model = sys.argv[3] if len(sys.argv) > 3 else "sonnet"
with track.lock(d):
    F = d / "status.json"; st = json.loads(F.read_text())
    for t in st["tasks"]:
        if t["id"] == tid: t["title"] = title; break
    else:
        st["tasks"].append({"id": tid, "title": title, "model": model, "state": "pending", "note": "", "start": None, "end": None})
    st["updated"] = time.time(); track.atomic_write(F, st)
    tf = d / "tasks.json"; tasks = json.loads(tf.read_text())
    for t in tasks:
        if t["id"] == tid: t["title"] = title; break
    else: tasks.append({"id": tid, "title": title, "model": model})
    tf.write_text(json.dumps(tasks, indent=1) + "\n")
