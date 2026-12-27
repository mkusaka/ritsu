"""Summarize each complete rotating metadata run, excluding round zero."""
import csv
from pathlib import Path
from statistics import median


def report(path):
    with path.open() as stream:
        rows = list(csv.DictReader(stream))
    engines = ("general", "shared", "tokio1", "tokio2")
    expected = [(engines[(i + offset) % 4], str(i), occupied)
                for i in range(41) for offset in range(4)
                for occupied in ("false", "true")]
    if [(r["engine"], r["round"], r["occupied"]) for r in rows] != expected:
        raise ValueError(f"{path}: incomplete or reordered pressure trace")
    print(path.name, "occupied p50_us p95_us median_allocs median_bytes")
    for engine in engines:
        for occupied in ("false", "true"):
            samples = [r for r in rows if r["round"] != "0" and
                       (r["engine"], r["occupied"]) == (engine, occupied)]
            times = sorted(int(r["elapsed_ns"]) for r in samples)
            if times[0] <= 0:
                raise ValueError(f"{path}: invalid elapsed time")
            print(engine, occupied, round(times[19] / 1000), round(times[37] / 1000),
                  median(int(r["allocations"]) for r in samples),
                  median(int(r["bytes"]) for r in samples))


if __name__ == "__main__":
    for rev in ("b1964809", "58be3240"):
        report(Path(__file__).with_name(f"class-pressure-{rev}.csv"))
