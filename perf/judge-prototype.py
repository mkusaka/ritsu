"""Applies the rules of docs/task-core-prototype.md#next-runs. Written before any result was seen.
perf/judge-prototype.py latency FILE...   the tables of `dissect`, one file for each host
perf/judge-prototype.py complete DIR      artifacts baseline-<group>-<host>/<group>.csv of one run
"""
import csv, re, statistics as st, sys
from pathlib import Path
med = st.median
def table(values, metrics, pairs):
    """values[scenario, metric, runtime, host][round]. Median of rounds, then of hosts."""
    scenes = list(dict.fromkeys((k[0], k[1]) for k in values if metrics is None or k[1] in metrics))
    for a, b in pairs:
        print(f"\n## {a} to {b}")
        for scene, metric in scenes:
            hosts = sorted({k[3] for k in values if k[:3] == (scene, metric, a)} & {k[3] for k in values if k[:3] == (scene, metric, b)})
            ratios = []
            for h in hosts:
                x, y = values[scene, metric, a, h], values[scene, metric, b, h]
                both = [x[n] / y[n] for n in x.keys() & y.keys() if y[n]]
                if both: ratios.append(med(both))
            if ratios:
                level = lambda name: med([med(values[scene, metric, name, h].values()) for h in hosts])
                print(f"{scene:22} {metric:12} {med(ratios):.3f}  hosts {' '.join(f'{r:.2f}' for r in ratios)}   {level(a):.4g} / {level(b):.4g}")
if sys.argv[1] == "latency":
    values, names = {}, None
    for host, path in enumerate(sys.argv[2:]):
        for line in Path(path).read_text().splitlines():
            line = line[line.index("|"):] if "|" in line else ""
            cells = [c.strip() for c in line.strip("| \n").split("|")]
            if "Runtime" in cells: names = cells
            if not re.match(r"closed-", cells[0]) or names is None or len(cells) != len(names): continue
            row = dict(zip(names, cells))
            low, high = (int(p.replace(",", "")) for p in row["Fewest and most replies of a connection"].split(" to "))
            row["spread"] = str((high - low) / ((high + low) / 2) if high else 0)
            for metric in names[3:] + ["spread"]:
                try: number = float(row[metric].replace(",", ""))
                except ValueError: continue
                values.setdefault((row["Scenario"], metric, row["Runtime"], host), {})[int(row["Round"])] = number
    pairs = [("proto-lazy", "ritsu"), ("proto-lazy", "tokio"), ("proto-lazy", "proto-lazy@h32"), ("proto-lazy@l1", "proto-lazy"), ("proto-lazy@b8", "proto-lazy")]
    table(values, ("Replies/s", "p99", "Waits/s", "Events per wait", "Unread p99", "spread"), pairs)
else:
    values = {}
    for path in sorted(Path(sys.argv[2]).glob("baseline-*/*.csv")):
        with open(path, newline="") as file:
            for row in csv.DictReader(file):
                values.setdefault((row["scenario"], row["metric"], row["runtime"], path.parent.name), {})[int(row["round"])] = float(row["value"])
    table(values, None, [("proto-lazy", o) for o in ("ritsu", "tokio", "proto-lazy-plain")]
          + [(f"proto-lazy-{v}", "proto-lazy-plain") for v in ("guards", "checked")])
