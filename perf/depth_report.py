"""Validate and summarize interleaved native file comparisons."""
import csv
from itertools import product
from pathlib import Path
from statistics import median


def summarize(path):
    engines = ("ritsu-native", "ritsu-blocking", "tokio", "smol")
    orders = ("ABBA", "BAAB")
    widths = (8, 32)
    expected = set(product(orders, range(1, 5), engines, widths, range(1, 8)))
    samples = {}
    with path.open(newline="") as source:
        rows = csv.reader(source)
        if next(rows) != "order,run,build,engine,depth,round,reads,total_ns,wave_p50_ns,wave_p99_ns".split(","):
            raise ValueError("Unexpected depth comparison schema")
        for order, run, build, engine, depth, trial, reads, total, mid, tail in rows:
            key = order, int(run), engine, int(depth), int(trial)
            if key not in expected or order[int(run) - 1] != build:
                raise ValueError(f"Duplicate or unexpected sample {key}")
            expected.remove(key)
            if int(reads) != 4096 or not 0 < int(mid) <= int(tail) <= int(total):
                raise ValueError(f"Invalid sample {key}")
            group = order, int(depth), engine, build
            samples.setdefault(group, []).append((int(total) / 4096, int(mid) / 1000, int(tail) / 1000))
    if expected:
        raise ValueError(f"Missing {len(expected)} samples")
    print("order depth engine A_ns/read B_ns/read change B_wave_p50_us B_wave_p99_us")
    for group in product(orders, widths, engines):
        before = median(row[0] for row in samples[group + ("A",)])
        after, mid, tail = map(median, zip(*samples[group + ("B",)]))
        print(*group, f"{before:.2f} {after:.2f} {after / before - 1:+.2%} {mid:.2f} {tail:.2f}")


if __name__ == "__main__":
    summarize(Path(__file__).with_name("depth-cdd1a8e6.csv"))
