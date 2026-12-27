"""Reproduce the matched blocking worker checks from archived runner output."""
import csv
from collections import Counter
from pathlib import Path
from statistics import median


def report(kind):
    path = Path(__file__).with_name(f"blocking-{kind}-021bede1.csv")
    with path.open() as source:
        rows = list(csv.DictReader(source))
    engines = ("ritsu", "tokio", "smol" if kind == "warm" else "ritsu_drain")
    jobs = {"161062118265": "ABBA", "161062118555": "BAAB"}
    samples = range(10) if kind == "warm" else range(1, 101)
    actual = Counter((r["job"], int(r["position"]), r["revision"], r["engine"],
                      int(r.get("round", r.get("sample")))) for r in rows)
    expected = Counter((j, p, rev, e, i) for j, order in jobs.items()
                       for p, rev in enumerate(order, 1) for e in engines for i in samples)
    if expected != actual:
        raise ValueError(f"Missing, duplicated or mislabeled {kind} data")
    for rev in "AB":
        for engine in engines:
            group = [r for r in rows if r["revision"] == rev and r["engine"] == engine
                     and r.get("round") != "0"]
            warm = kind == "warm"
            if warm and any(int(r["jobs"]) != 2048 for r in group):
                raise ValueError("Wrong job count")
            key = "p50_ns" if warm else "elapsed_ns"
            values = sorted(int(r[key]) for r in group)
            tail = (median(int(r["p99_ns"]) for r in group) if warm else
                    values[(99 * len(values) + 99) // 100 - 1])
            runs = [median(int(r[key]) for r in group
                           if r["job"] == j and int(r["position"]) == p)
                    for j, order in jobs.items() for p, v in enumerate(order, 1) if rev == v]
            costs = [median(int(r[k]) for r in group) / (2048 if warm else 1)
                     for k in ("allocations", "bytes")]
            print(kind, rev, engine, len(values), median(values), tail, *costs, min(runs), max(runs))


def cancellation():
    with Path(__file__).with_name("blocking-cancel.csv").open() as source:
        rows = list(csv.DictReader(source))
    jobs = {"161063290111": "BAAB", "161063290157": "ABBA",
            "161064063327": "BAAB", "161064063361": "ABBA"}
    expected = Counter((job, position, rev, polls, r) for job, order in jobs.items()
                       for position, rev in enumerate(order, 1) for polls in range(3)
                       for r in range(10))
    actual = Counter((r["job"], int(r["position"]), r["revision"], int(r["polls"]),
                      int(r["round"])) for r in rows)
    if actual != expected:
        raise ValueError("Invalid cancellation samples")
    for r in rows:
        first = int(r["round"] == "0" and r["polls"] == "1")
        n = 4096 if int(r["polls"]) else 0
        if tuple(int(r[k]) for k in ("iterations", "frame_bytes", "allocations", "bytes")) != (
            4096, 176, n + first, n * 56 + first * 368
        ):
            raise ValueError(f"Unexpected capture costs: {r}")
    print("job revision polls median_ns tail_ns")
    for job in jobs:
        for rev in "AB":
            for polls in "012":
                group = [r for r in rows if r["job"] == job and r["revision"] == rev
                         and r["polls"] == polls and int(r["round"]) > 0]
                print(job, rev, polls, *(median(int(r[k]) for r in group)
                                        for k in ("p50_ns", "p99_ns")))


if __name__ == "__main__":
    print("case revision engine samples median_ns tail_ns allocations bytes run_min_ns run_max_ns")
    for case in ("warm", "cold"):
        report(case)
    cancellation()
