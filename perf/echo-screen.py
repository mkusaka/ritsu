#!/usr/bin/env python3
"""Judge the paired echo screen's CSVs; workflow correctness jobs must also pass."""
import argparse
from collections import defaultdict
import csv
import math
from pathlib import Path
import re
from statistics import median

REFERENCES = ("ritsu", "tokio")
LAZY = "proto-lazy"
ADAPTIVE = "proto-lazy-adaptive"
DUPLICATE = ADAPTIVE + "@w2"
JOINED = "proto-lazy-shards"
SERVICE = ("blocked-worker-first", "blocked-worker-series")
HELP_ARMS = (LAZY, ADAPTIVE, DUPLICATE, JOINED)
LIGHT = {"single-5000": 5000, "single-5000-64": 5000, "single-20000": 20_000,
         "single-20000-64": 20_000, "even-paced": 5000, "paced-64": 20_000}
TRAFFIC = LIGHT | {"rest-burst-64": 80, "closed-64-64": None,
                   "busy-worker": 5000, "blocked-worker": 5000}
METRICS = ("cpu_us", "p99_us", "per_second")
MACHINES = {"x64": "x86_64", "arm64": "aarch64"}


def load(root):
    revision, data = None, {}
    for arch, machine in MACHINES.items():
        data[arch] = []
        for host in (1, 2, 3):
            folder = root / arch / f"baseline-any-{host}"
            env = (folder / "environment.txt").read_text().splitlines()
            if (not env or not re.fullmatch(r"[a-f0-9]{40}(?:[a-f0-9]{24})?", env[0])
                    or "release: 1.101.0" not in env or f"host: {machine}-unknown-linux-gnu" not in env):
                raise ValueError(f"{folder}: checkout or stable 1.101.0 architecture metadata missing")
            if revision is not None and revision != env[0]:
                raise ValueError(f"{folder}: checkout differs from {revision}")
            revision = env[0]
            rows = defaultdict(dict)
            with (folder / "any.csv").open(newline="") as file:
                for r in csv.DictReader(file):
                    key = r["scenario"], r["runtime"], int(r["round"])
                    metric = r["metric"]
                    if metric in rows[key]:
                        raise ValueError(f"{folder}: duplicate {key} {metric}")
                    rows[key][metric] = float(r["value"])
            data[arch].append(rows)
    print(f"All six artifacts use {revision} and stable 1.101.0")
    return data


def qualifies(row, case):
    p99, tail = row.get("p99_us", 0), row.get("p999_us", 0)
    if not (0 < p99 <= tail < math.inf):
        return False
    if case in SERVICE:
        return True
    if not all(0 < row.get(key, 0) < math.inf for key in METRICS):
        return False
    rate = TRAFFIC[case]
    if rate and not .99 * rate <= row["per_second"] <= 1.01 * rate:
        return False
    if case.startswith("single-") or case == "rest-burst-64":
        if not 0 <= row.get("launch_p99_us", math.inf) <= 100:
            return False
    return case != "rest-burst-64" or .75 <= row.get("near", 0) <= 1


def matched(rows, case, arms, label):
    pairs = [{arm: rows[case, arm, i] for arm in arms} for i in range(8)]
    pairs = [p for p in pairs if all(qualifies(r, case) for r in p.values())]
    if len(pairs) < 3:
        raise ValueError(f"{label}: only {len(pairs)} qualified common rounds")
    if case in TRAFFIC:
        for key in METRICS:
            if not .97 <= ratio(pairs, DUPLICATE, ADAPTIVE, key) <= 1.03:
                raise ValueError(f"{label}: duplicate {key} outside the 3% band")
    else:
        for arm in arms:
            row = rows[case, arm, 0]
            credited, other = ("patrol_fraction", "call_fraction") if arm == LAZY else ("call_fraction", "patrol_fraction")
            if not (.98 <= row.get(credited, 0) <= 1 and 0 <= row.get(other, 1) <= .02):
                raise ValueError(f"{label}: {arm} missing or wrong rescue attribution")
    return pairs


def ratio(pairs, arm, control, key):
    return median(p[arm][key] / p[control][key] for p in pairs)


def screen(data, before):
    old = JOINED + "+" + before
    arms = (*REFERENCES, LAZY, ADAPTIVE, DUPLICATE, old, JOINED)
    passed = True
    for arch, rows in data.items():
        for case in (*TRAFFIC, *SERVICE):
            host_pairs = [matched(host, case, arms if case in TRAFFIC else HELP_ARMS,
                                  f"{arch} {case} host {i}") for i, host in enumerate(rows, 1)]
            keys = ("cpu_us", "p99_us", "p999_us") if case in TRAFFIC else ("p99_us", "p999_us")
            metrics = {key: [median(p[JOINED][key] for p in host) for host in host_pairs] for key in keys}
            print(f"{arch} {case}: pairs {[len(host) for host in host_pairs]}, joined {metrics}")
            if case == SERVICE[0]:
                first = metrics["p99_us"]
                print(f"  first help p99 µs {first}; maximum host median ≤12000")
                passed &= max(first) <= 12000
                continue
            if case == SERVICE[1]:
                rules = [(LAZY, "p99_us", 0, 2)]
            else:
                controls = (old,) if case == "rest-burst-64" else (old, ADAPTIVE)
                rules = [(control, key, .98 if key == "per_second" else 0,
                          math.inf if key == "per_second" else 1.03)
                         for control in controls for key in METRICS]
                if case != "rest-burst-64":
                    rules.append((LAZY, "p99_us", 0, 1.03))
                if case in LIGHT:
                    ref = min(REFERENCES, key=lambda arm: median(
                        median(p[arm]["cpu_us"] for p in host) for host in host_pairs))
                    rules.append((ref, "cpu_us", 0, 1.03))
            for control, key, low, high in rules:
                ratios = [ratio(host, JOINED, control, key) for host in host_pairs]
                result = max(ratios) if case in SERVICE else median(ratios)
                ok = low <= result <= high
                print(f"  {key} / {control}: {' '.join(f'{r:.3f}' for r in ratios)}, "
                      f"{'max' if case in SERVICE else 'median'} {result:.3f}: {'pass' if ok else 'miss'}")
                passed &= ok
    return passed


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path, help="root containing x64/ and arm64/ artifact directories")
    parser.add_argument("--before", default="c33085b0", help="unchanged joined arm used in dispatch")
    args = parser.parse_args()
    try:
        passed = screen(load(args.root), args.before)
    except (ValueError, KeyError, OSError) as error:
        parser.exit(2, f"no verdict: {error}\n")
    print("Paired screen passes; also verify Actions checks" if passed else "Paired screen misses its limits")
    return int(not passed)


if __name__ == "__main__":
    raise SystemExit(main())
