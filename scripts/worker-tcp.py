"""Measure fixed and migrating loopback endpoints after sampling host load."""
import csv
import io
import json
import os
from pathlib import Path
import statistics
import subprocess
import sys
import time

LABELS = {
    "fixed-native", "atomic-native", "embedded-native",
    "fixed-worker", "embedded-worker",
    "split-native", "split-tokio", "split-dedicated",
    "shared-native", "shared-tokio", "shared-dedicated",
}


def ticks():
    allowed = {f"cpu{i}" for i in os.sched_getaffinity(0)}
    cores = {}
    for line in Path("/proc/stat").read_text().splitlines():
        cpu, *fields = line.split()
        if cpu in allowed:
            # Count steal as busy. Guest ticks already occur in user and nice.
            values = list(map(int, fields[:8]))
            cores[cpu] = sum(values), values[3], values[7]
    if cores.keys() != allowed:
        raise RuntimeError("CPU affinity changed or counters unavailable")
    return cores


def fractions(before, after):
    for cpu, (total, idle, steal) in before.items():
        now, free, lost = after[cpu]
        yield (free - idle) / (now - total), (lost - steal) / (now - total)


def report(output, labels=LABELS):
    rows = list(csv.DictReader(io.StringIO(output)))
    if len(rows) != len(labels) ** 2:
        raise ValueError("incomplete comparison")
    for i, row in enumerate(rows):
        number, position = divmod(i, len(labels))
        if int(row["round"]) != number or int(row["trips"]) != 4096:
            raise ValueError("unexpected round or sample count")
        if number and row["scheduler_io"] != rows[(position + number) % len(labels)]["scheduler_io"]:
            raise ValueError("sample order did not rotate")
        if not 0 < int(row["p50_ns"]) <= int(row["p99_ns"]) <= int(row["p999_ns"]):
            raise ValueError("invalid percentile")
    if {r["scheduler_io"] for r in rows[:len(labels)]} != labels:
        raise ValueError("missing or duplicate control")
    print("median_label,p50_ns,p99_ns,p999_ns,allocations,bytes")
    for label in sorted(labels):
        group = [r for r in rows if r["scheduler_io"] == label]
        fields = ["p50_ns", "p99_ns", "p999_ns", "allocations", "bytes"]
        print(label, *(statistics.median(int(r[k]) for r in group) for k in fields), sep=",")


def parked(rows):
    samples = [line.split(",") for line in rows.splitlines() if line.startswith("epoll_sample,")]
    labels = ["Shared", "Dedicated", "Parked", "Interruptible", "Local"]
    if len(samples) != 10 * len(labels):
        raise ValueError("incomplete epoll sample")
    for i, (_, label, number, count, median, tail, high) in enumerate(samples):
        if int(number) != i // len(labels) or label != labels[(i + i // len(labels)) % len(labels)] or int(count) != 4096:
            raise ValueError("unbalanced epoll sample")
        if not 0 < int(median) <= int(tail) <= int(high):
            raise ValueError("invalid epoll percentile")
    for label in labels:
        group = [r for r in samples if r[1] == label]
        print("epoll_median", label,
              *(statistics.median(int(r[k]) for r in group) for k in range(4, 7)), sep=",")


def loaded(rows):
    samples = [line.split(",") for line in rows.splitlines() if line.startswith("epoll_load,")]
    cases = [(mode, tx, rx) for tx, rx in [(1, 1), (8, 0), (0, 8)] for mode in ("Shared", "Local")]
    n = len(cases)
    if len(samples) != n * n:
        raise ValueError("incomplete loaded sample")
    for i, (_, mode, tx, rx, number, count, median, tail, high) in enumerate(samples):
        if int(number) != i // n or (mode, int(tx), int(rx)) != cases[(i + i // n) % n]:
            raise ValueError("unbalanced loaded sample")
        if int(count) != 4096 or not 0 < int(median) <= int(tail) <= int(high):
            raise ValueError("invalid loaded percentile")
    for mode, tx, rx in cases:
        group = [r for r in samples if r[1:4] == [mode, str(tx), str(rx)]]
        print("epoll_load_median", mode, tx, rx,
              *(statistics.median(int(r[k]) for r in group) for k in range(6, 9)), sep=",")


def main(binary):
    is_parked = binary in ("--parked", "--loaded")
    competing = sys.argv[2:] == ["--competing"]
    command = [binary, "--competing"] if competing else [binary]
    if is_parked:
        output = subprocess.check_output([
            "cargo", "+stable", "test", "--locked", "--release", "-p", "ritsu",
            "--lib", "--no-run", "--message-format=json"
        ], text=True)
        programs = [obj["executable"] for obj in map(json.loads, output.splitlines())
                    if obj.get("executable") and obj["target"]["name"] == "ritsu"]
        program, = programs
        case = "loaded" if binary == "--loaded" else "worker"
        command = [program, f"io::driver::parked::{case}_epoll_placement", "--exact", "--nocapture"]
    print("allowed_cpus", sorted(os.sched_getaffinity(0)))
    for _ in range(5):
        before = ticks()
        time.sleep(2)
        start = ticks()
        idle = min(x for x, _ in fractions(before, start))
        print(f"min_idle_before={idle:.4f}", flush=True)
        if idle >= 0.95:
            break
    result = subprocess.run(command, check=True, timeout=120, text=True, stdout=subprocess.PIPE,
                            env={**os.environ, "RITSU_EPOLL_SAMPLE": "1"})
    finish = ticks()
    steal = max(x for _, x in fractions(start, finish))
    time.sleep(2)
    after = min(x for x, _ in fractions(finish, ticks()))
    print(f"max_steal_during={steal:.4f} min_idle_after={after:.4f}")
    print("low_noise_sample", min(idle, after) >= 0.95 and steal <= 0.01)
    print(result.stdout, end="")
    if competing:
        labels = {f"{name}-{tx}-{rx}" for name in ("ritsu", "worker", "tokio")
                  for tx, rx in ((1, 1), (8, 0), (0, 8))}
        report(result.stdout, labels)
    else:
        {"--parked": parked, "--loaded": loaded}.get(binary, report)(result.stdout)


if __name__ == "__main__":
    main(sys.argv[1])
