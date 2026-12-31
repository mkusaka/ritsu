"""Check warm allocation histograms; a capacity step is not a typical connection."""

import ast
from collections import Counter
import os
from pathlib import Path
import subprocess
import sys

binary = os.environ.get("CONNMEM_BIN") or Path(__file__).parent / "target/release/connmem"


def histogram(row):
    total, data = row.split(": ", 1)[1].split(" ", 1)
    hist = ast.literal_eval(data)
    size = sum(n * k for (_, n), k in hist.items())
    assert total == f"{size}/{sum(hist.values())}"
    return total, data


for core in ("current", "proto", "tokio"):
    for kind in sys.argv[1:] or ("tcp", "timer", "h1", "h2", "tls", "https", "ws"):
        lines = subprocess.check_output([binary, core, kind], text=True, timeout=30).splitlines()
        phases = ("idle", "small", "bulk") if kind == "https" else ("parked",)
        stride = len(phases) + 1
        assert len(lines) == 32 * stride
        warm = Counter()
        for i, rows in enumerate(zip(*(iter(lines),) * stride, strict=True)):
            hist = tuple(histogram(row) for row in rows[:-1])
            if i >= 10:
                warm[hist, rows[-1]] += 1
        (hist, busy), matches = warm.most_common(1)[0]
        print(core, kind, f"{matches}/22", busy, flush=True)
        for phase, (total, data) in zip(phases, hist, strict=True):
            print(f"  {phase} {total} {data}", flush=True)
        assert matches >= 3, warm
