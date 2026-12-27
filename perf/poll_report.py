"""Validate and summarize one poll_intervals.py sample matrix."""
import csv
import itertools
import math
from statistics import median
import sys


def report(path):
    with open(path, newline="") as handle:
        rows = list(csv.DictReader(handle))
    edges = any(row["variant"] == "inline" for row in rows)
    variants = ("50", "inline", "tokio") if edges else ("50", "25", "100", "tokio")
    cases = [("closed", 64), ("closed", 16384), ("paced", 64)]
    rounds = range(9 if edges else 8)
    expected = set(itertools.product(cases, variants, rounds))
    by_key = {}
    metrics = ("per_second", "p50_us", "p99_us", "cpu_us_per_reply")
    for row in rows:
        variant = row["variant"]
        key = ((row["scenario"], int(row["payload"])), variant, int(row["round"]))
        expected.remove(key)
        if (row["path"] != "unix" or row["mode"] != "plain" or int(row["conns"]) != 1000
                or row["load"] != ("20000" if row["scenario"] == "paced" else "closed")
                or int(row["conn_min"]) <= 0
                or int(row["polling"]) != (0 if variant == "tokio" else 2)
                or int(row["samples"]) != int(row["owner0_samples"]) + int(row["owner1_samples"])):
            raise ValueError(key)
        values = [float(row[m]) for m in metrics]
        if not all(math.isfinite(v) and v > 0 for v in values) or values[1] > values[2]:
            raise ValueError(key)
        by_key[key] = values
    if expected:
        raise ValueError(expected)
    print(path, "variant", *metrics, "wins_vs_50")
    for case, variant in itertools.product(cases, variants):
        series = [by_key[case, variant, i] for i in rounds]
        wins = sum(series[i][0] > by_key[case, "50", i][0] for i in rounds)
        print(*case, variant, *(f"{median(v):.3f}" for v in zip(*series)), wins)


if __name__ == "__main__":
    if not sys.argv[1:]:
        raise SystemExit("expected one or more CSV paths")
    for filename in sys.argv[1:]:
        report(filename)
