"""Validate an embedded_wakes --sweep or --reuse run and emit one row per size and limit."""
import csv
import statistics
import sys
from collections import defaultdict

rows = defaultdict(list)
layouts = defaultdict(dict)
reader = csv.DictReader(sys.stdin)
retained = "escaped_bytes" in reader.fieldnames
for row in reader:
    key = tuple(int(row[k]) for k in ("limit", "capture", "output"))
    if int(row["round"]):
        rows[key].append(row)

assert len(rows) == 80
output = csv.writer(sys.stdout, lineterminator="\n")
fields = ("tasks", "allocations", "bytes")
if retained:
    fields = ("layout", *fields, "escaped_bytes")
output.writerow(("limit", "capture", "output", *fields, "median_ns"))
for (limit, capture, result), samples in sorted(rows.items()):
    assert sorted(int(s["round"]) for s in samples) == list(range(1, 11))
    (observed,) = {tuple(s[k] for k in fields) for s in samples}
    levels = layouts[capture, result]
    if retained and any(levels.values()):
        assert observed[0] == "embedded", "larger limit reverted to separate"
    levels[limit] = retained and observed[0] == "embedded"
    ns = statistics.median(int(s["ns"]) for s in samples)
    output.writerow((limit, capture, result, *observed, ns))

assert len(layouts) == 10
for levels in layouts.values():
    assert len(levels) == 8
    if retained:
        assert not levels[0] and levels[max(levels)]
