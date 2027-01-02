#!/usr/bin/env python3
"""Run the fixed duplicate/dose screen and combine the three host receipts."""

import json
import os
import runpy
import subprocess
import sys
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parents[2] / "scripts"
TOOL = SCRIPTS / "prof-assert.py"
sys.path.insert(0, str(SCRIPTS))
P = runpy.run_path(str(TOOL))
DOSES = (0, 1, 2, 5, 10)
REPEATS = 3
# The fastest host in round one got only 444 user samples at 600M loops.
N = "1800000000"
LEAF = "profassert_planted"


def collect(binary, root, event):
    root.mkdir(parents=True, exist_ok=False)

    def record(event, name, dose):
        out = root / name
        cmd = [sys.executable, str(TOOL), "run", "--out", str(out), "--event", event, str(binary), "--", N]
        result = subprocess.run(cmd, env=dict(os.environ, PROF_DOSE=str(dose)), capture_output=True, text=True)
        receipt = f"{name}: exit {result.returncode}\n{result.stdout}{result.stderr}"
        (root / f"{name}.txt").write_text(receipt)
        if f"ok,{N},{dose}" in result.stdout and (out / "profile.json").is_file():
            p = P["load"](out)
            # Keep normalized evidence and receipts, not every full perf ring dump.
            (out / "perf.data").unlink(missing_ok=True)
            (out / "perf-script.txt").unlink(missing_ok=True)
            return p
        return None

    first = record(event, "first-probe", 0)
    if first is None:
        print(f"Inconclusive: {event} did not produce a target receipt and normalized profile")
        return
    event = first["settings"][2]
    for dose in DOSES:
        for i in range(REPEATS):
            arms = (("base", 0), ("trial", dose))
            if (i + DOSES.index(dose)) % 2:
                arms = arms[::-1]
            for arm, value in arms:
                record(event, f"{dose}-{i}-{arm}", value)
    print(f"Collected {event} on one host; see artifact receipts for acquisition errors")


def analyze(root):
    hosts = sorted(root.glob("host-*"))
    try:
        if len(hosts) != 3:
            raise ValueError("need three hosts")
        anchor = P["load"](hosts[0] / "0-0-base")
        labels = set()
        paired = {dose: [] for dose in DOSES}
        for host in hosts:
            host_id = P["load"](host / "0-0-base")["host"]
            labels.add(host_id)
            for dose in DOSES:
                for i in range(REPEATS):
                    a, b = (P["load"](host / f"{dose}-{i}-{label}") for label in ("base", "trial"))
                    for p in (a, b):
                        P["compatible"](anchor, p)
                        if p["sha256"] != anchor["sha256"] or p["host"] != host_id:
                            raise ValueError("binary hash or within-host pairing changed")
                    pair = P["controls"](a, [(host / f"{dose}-{i}-base", host / f"{dose}-{i}-trial")], "user")[0]
                    if any(LEAF not in arm[0] for arm in pair):
                        raise ValueError(f"{LEAF} not found as a physical leaf in {host.name}, dose {dose}, pair {i}")
                    paired[dose].append([P["bound"](arm, LEAF) for arm in pair])
        if len(labels) != 3:
            raise ValueError("controls did not run on three distinct hosts")
    except (OSError, ValueError) as err:
        print(f"Inconclusive: {err}; no sampled-share deny recommendation")
        return
    duplicates = paired[0]
    upper = [max(b[1] - a[0], a[1] - b[0]) for a, b in duplicates]
    spread = max(upper)
    false_alarms = 0
    for i, (a, b) in enumerate(duplicates):
        held_out = i // REPEATS * REPEATS
        training = upper[:held_out] + upper[held_out + REPEATS:]
        false_alarms += max(b[0] - a[1], a[0] - b[1]) > max(training)
    print(f"{anchor['settings'][2]} | exe {anchor['sha256']} | three hosts | nine duplicate pairs | spread ≤{spread:.3f} pp")
    print(f"False alarms holding out each host in turn: {false_alarms}/9 (target 0/9)")
    smallest = None
    for dose in DOSES:
        lower = [b[0] - a[1] for a, b in paired[dose]]
        caught = sum(delta > spread for delta in lower)
        print(f"{dose:2}% more loops: smallest conservative change {min(lower):+.3f} pp; caught {caught}/9")
        if dose and caught == 9 and smallest is None:
            smallest = dose
    print(f"Smallest tested dose caught on every host: {smallest if smallest is not None else 'none'}")
    print("Keep the sampled CI gate off: a fixture spread does not transfer to a Ritsu workload or bound a false-positive rate.")


def catalog(root):
    print("operation\tcore\tevent\ttotal samples\trank\tself % (of whole-process weight)\tphysical symbol")
    for op in ("spawn", "wake", "h1", "h2", "ws"):
        for core in ("ritsu", "proto-lazy"):
            path = root / f"{op}-{core}"
            try:
                p = P["load"](path)
            except (OSError, ValueError) as error:
                print(f"{op}\t{core}\tunavailable\t0\t-\t-\t{error.strerror if isinstance(error, OSError) else error}")
                continue
            rows = p["rows"]
            ok, n, *_ = P["quality"](rows, p["lost"])
            prefix = f"{op}\t{core}\t{p['settings'][2]}\t{n}"
            if not ok or n < P["MIN_SAMPLES"] or p["settings"][4] != "user+kernel" or any(r[1] == "unclassified" for r in rows):
                print(f"{prefix}\t-\t-\tinconclusive: leaf quality, privilege coverage or sample count")
                continue
            shares, unknown = P["shares"](rows)
            for i, (symbol, share) in enumerate(sorted(shares.items(), key=lambda kv: (-kv[1], kv[0]))[:10], 1):
                print(f"{prefix}\t{i}\t{share:.2f}\t{symbol}")
            print(f"{prefix}\t-\t{unknown:.2f}\t[unattributed]")


if __name__ == "__main__":
    if sys.argv[1] == "collect":
        collect(Path(sys.argv[2]).resolve(), Path(sys.argv[3]), sys.argv[4] if len(sys.argv) > 4 else "cpu-clock")
    elif sys.argv[1] == "analyze":
        analyze(Path(sys.argv[2]))
    elif sys.argv[1] == "catalog":
        catalog(Path(sys.argv[2]))
    else:
        raise SystemExit("expected collect BINARY DIRECTORY, analyze ARTIFACT_DIRECTORY, or catalog DIRECTORY")
