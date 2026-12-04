#!/usr/bin/env python3
"""X-01: every capability a surface claims in contracts/surfaces.md has a test on that surface.

Convention
----------
* Each row of the capability x surface table maps to a short capability id (CAP_IDS below).
  A new row without an id fails the check, so the table and this script cannot drift apart.
* A test "covers" capability <id> on a surface when a test file of that surface contains the tag
  ``cap:<id>`` (in a comment, a test title or a doc string) or ``cap_<id_with_underscores>``
  (usable inside a Rust/TS test-function name), e.g.

      // cap:record                    (TS/JS comment)
      fn s05_cap_configure_idempotent  (Rust test name)
      test("cap:export png snapshot", ...)

* A cell claims the capability unless it is empty, "—"/"-", or starts with "n/a".
* A surface is PENDING (missing tags are warnings) only while it has no test files at all, or when
  named in --pending. Every surface with tests is finished: a missing tag there is a failure (exit 1).
  (X01: Rust client and GPUI were pending by default until they gained tagged tests; no longer.)
  Parse errors exit 2.

Usage: scripts/check_surfaces.py [--pending "Surface A,Surface B"] [--hints]
  --hints  for each missing pair, list test files that mention the capability's keywords
           (a hint only; keywords never count as coverage).
"""

from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SURFACES_MD = ROOT / "specs/001-neon-spectrum/contracts/surfaces.md"

# Capability row (prefix match on the table's first column) -> id.
CAP_IDS = {
    "Open source by URI": "open-source",
    "List sources/devices": "list-sources",
    "Configure FFT/window/avg": "configure",
    "Zoom FFT band": "zoom",
    "Add/remove view": "views",
    "Multiple meshes bound to streams/bands": "multi-mesh",
    "Pause/resume/seek": "transport",
    "Export PNG/JSON/CSV": "export",
    "Emit pipeline diagram": "pipeline-d2",
    "Record raw stream": "record",
}

# Hint keywords (never count as coverage).
HINTS = {
    "open-source": ["--source", "open"],
    "list-sources": ["sources", "list_sources"],
    "configure": ["configure", "fft"],
    "zoom": ["zoom"],
    "views": ["view"],
    "multi-mesh": ["mesh"],
    "transport": ["pause", "seek"],
    "export": ["snapshot", "png", "csv"],
    "pipeline-d2": ["pipeline", "d2"],
    "record": ["record"],
}

# Surface column -> test locations (dirs are searched recursively; files matched by TEST_FILE).
SURFACE_TESTS = {
    "CLI": ["apps/cli/tests"],
    "REST/WS": ["crates/sa-server/tests", "crates/sa-server/src"],
    "Web": ["web/e2e", "web/tests", "web/src"],
    "Rust client": ["apps/client/tests", "apps/client/src"],
    "Electron": ["electron/tests"],
    "GPUI": ["apps/gpui/tests", "apps/gpui/src"],
    "Keyboard": ["web/e2e", "web/tests", "electron/tests", "apps/client/tests", "apps/gpui/tests"],
}

TEST_FILE = re.compile(r"(\.spec\.[cm]?[jt]sx?|\.test\.[cm]?[jt]sx?)$")
SKIP_DIRS = {"node_modules", "dist", "target", "__screenshots__", "test-results", "pkg"}


def is_test_file(p: Path) -> bool:
    if TEST_FILE.search(p.name):
        return True
    if p.suffix == ".rs":
        # Integration tests anywhere under tests/; unit tests in src only when they carry a test module.
        if "tests" in p.parts:
            return True
        try:
            return "#[cfg(test)]" in p.read_text(errors="replace")
        except OSError:
            return False
    return "tests" in p.parts and p.suffix in {".ts", ".tsx", ".js", ".mjs", ".py", ".sh"}


def test_files(rel_dirs: list[str]) -> list[Path]:
    out: list[Path] = []
    for rel in rel_dirs:
        d = ROOT / rel
        if not d.is_dir():
            continue
        for p in sorted(d.rglob("*")):
            if p.is_file() and not (SKIP_DIRS & set(p.relative_to(ROOT).parts)) and is_test_file(p):
                out.append(p)
    return out


def claims(cell: str) -> bool:
    c = cell.strip().strip("`").strip()
    return bool(c) and c not in {"—", "-", "–"} and not c.lower().startswith("n/a")


def parse_table(text: str) -> tuple[list[str], list[tuple[str, list[str]]]]:
    rows = [ln for ln in text.splitlines() if ln.lstrip().startswith("|")]
    if len(rows) < 3:
        raise ValueError("no capability table found")
    split = lambda ln: [c.strip() for c in ln.strip().strip("|").split("|")]
    header = split(rows[0])
    body = []
    for ln in rows[2:]:
        cells = split(ln)
        if len(cells) != len(header):
            raise ValueError(f"row has {len(cells)} cells, header has {len(header)}: {ln}")
        body.append((cells[0], cells[1:]))
    return header[1:], body


def cap_id(name: str) -> str:
    for prefix, cid in CAP_IDS.items():
        if name.startswith(prefix):
            return cid
    raise ValueError(f"capability {name!r} has no id in CAP_IDS (scripts/check_surfaces.py)")


def tag_re(cid: str) -> re.Pattern[str]:
    # re.escape() escapes '-' too, so join the escaped parts instead of replacing '-' afterwards.
    body = "[-_]".join(re.escape(part) for part in cid.split("-"))
    return re.compile(rf"\bcap[:_]{body}\b")


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--pending", default="", help="comma-separated surfaces still in progress (surfaces without any test file are always pending)")
    ap.add_argument("--hints", action="store_true", help="list candidate test files for missing pairs")
    a = ap.parse_args()
    pending = {s.strip() for s in a.pending.split(",") if s.strip()}

    try:
        surfaces, rows = parse_table(SURFACES_MD.read_text())
        unknown = [s for s in surfaces if s not in SURFACE_TESTS]
        if unknown:
            raise ValueError(f"surface column(s) {unknown} have no test locations in SURFACE_TESTS")
        caps = [(name, cap_id(name), cells) for name, cells in rows]
    except (OSError, ValueError) as e:
        print(f"X-01: ERROR {e}", file=sys.stderr)
        return 2

    texts = {s: [(p, p.read_text(errors="replace")) for p in test_files(SURFACE_TESTS[s])] for s in surfaces}
    pending |= {s for s in surfaces if not texts[s]}
    ok = missing = warn = 0
    for name, cid, cells in caps:
        rx = tag_re(cid)
        for surface, cell in zip(surfaces, cells):
            if not claims(cell):
                continue
            hits = [p for p, t in texts[surface] if rx.search(t)]
            if hits:
                ok += 1
                print(f"ok      {cid:<13} {surface:<12} {', '.join(str(h.relative_to(ROOT)) for h in hits)}")
                continue
            if surface in pending:
                warn += 1
                state = "PENDING" if texts[surface] else "PENDING (no tests yet)"
                print(f"{state:<7} {cid:<13} {surface:<12} no test tagged cap:{cid}")
            else:
                missing += 1
                print(f"MISSING {cid:<13} {surface:<12} no test tagged cap:{cid}")
            if a.hints:
                words = HINTS.get(cid, [])
                cands = [p for p, t in texts[surface] if any(w in t for w in words)]
                for p in cands[:5]:
                    print(f"          hint: {p.relative_to(ROOT)}")
    print(f"X-01: {ok} covered, {missing} missing on finished surfaces, {warn} pending ({', '.join(sorted(pending)) or 'none'})")
    return 1 if missing else 0


if __name__ == "__main__":
    sys.exit(main())
