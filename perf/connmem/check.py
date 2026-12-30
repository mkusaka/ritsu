"""Check warm allocation histograms; a capacity step is not a typical connection."""

import ast
from collections import Counter
from pathlib import Path
import subprocess
import sys

binary = Path(__file__).parent / "target/release/connmem"
for core in ("current", "proto", "tokio"):
    for kind in sys.argv[1:] or ("tcp", "timer", "h1", "h2", "tls", "ws"):
        lines = subprocess.check_output([binary, core, kind], text=True, timeout=30).splitlines()
        assert len(lines) == 64
        warm = Counter()
        for i in range(32):
            prefix, data = lines[2 * i].split(": ", 1)[1].split(" ", 1)
            hist = ast.literal_eval(data)
            size = sum(n * k for (_, n), k in hist.items())
            assert prefix == f"{size}/{sum(hist.values())}"
            if i >= 10:
                warm[prefix, data, lines[2 * i + 1]] += 1
        (total, data, busy), matches = warm.most_common(1)[0]
        print(core, kind, f"{matches}/22", total, busy, data, flush=True)
        assert matches >= 3, warm
