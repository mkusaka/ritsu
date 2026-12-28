"""What a second worker costs, on one physical core and on two.

    python3 perf/multicore/second.py plan
    python3 perf/multicore/second.py run --out DIR [--rounds N]
    python3 perf/multicore/second.py report DIR...

On GitHub's runners two workers share the two threads of one core, so nobody could tell a property of
the runtime from one of hardware threads. Everything but the cells and the rule comes from measure.py.
"""
import argparse
import csv
import json
import re
import statistics
import subprocess
import sys
from pathlib import Path

import measure
from measure import CORE, baseline, defaults

# ---- Fixed before the first run. Do not adjust it to a result. ----

ROUNDS, COUNTED = 10, 2
# Rule 1 keeps a small load together, and waits for this answer. Both commits have the same base, and
# the first one only takes the rule back.
BEFORE, AFTER = f"{CORE}+6fa2a78d", f"{CORE}+969bbd0e"
LOADS = {"20,000/s, 1,000": ("20000", 1000), "5,000/s, 1,000": ("5000", 1000)}
AGAIN = "1 worker, again"
ALONE, THREADS, CORES, SHARED = "1 worker", "2 on the threads of a core", "2 on two cores", "2 on one CPU"
METRICS = {"cpu_us": "CPU per reply, us", "p50_us": "p50, us", "p99_us": "p99, us", "p999_us": "p99.9, us"}
EVENTS = ("cycles", "instructions", "cache-misses", "context-switches", "cpu-migrations")
PLAN = f"""- **Arms.** The new core without rule 1 (6fa2a78d) and Tokio with one worker on one CPU, two workers on the two threads of one core, two
  workers on two cores whose other threads stay idle, and two workers on one CPU. The arm with threads needs a
  machine with two of them. The reference is Ritsu with two workers and all connections on one of them.
  The core with rule 1 (969bbd0e) has two workers on one core and on two.
  One worker of the core without rule 1 runs twice in each round. If that ratio is {measure.CLEAR}% or more away from 1, the cell cannot
  tell the others apart either.
- **Load.** 64 bytes and {'; '.join(f'{load} connections' for load in LOADS)}. The client has four other cores.
- **The machine is judged first,** as in measure.py. Another job takes the place of one that is refused.
- **Order.** {ROUNDS} rounds. A round visits every arm of a load once, and the order moves on by one with each round.
- **Sample.** As in measure.py: a new server, {measure.LONG_WARM} ms of warm-up, {measure.WINDOW} ms measured. It counts only if the client
  started 99% of the requests less than {measure.MOST_LAG} us late and other guests took less than {measure.MOST_STEAL:.0%} of the time.
- **Result.** The median of the ratios to one worker within a round, then the median of the jobs. An arm costs more
  or less if every job has at least {measure.CLEAR}% with {measure.AGREE:.0%} of its rounds on that side. p99.9 at 5,000 requests/s rests on
  10 requests for each sample and is only shown.
- **Reading.** If two cores also cost clearly more CPU than one worker, it pays on real cores to keep a small load
  together. If they cost about the same, most of that gain is a property of hardware threads.
- Hardware counters come from {COUNTED} more rounds, whose times are not used.
"""


def arms(machine):
    """Runtime, workers and CPUs of every arm. The first core is left to the system, the last four to the client."""
    if len(machine) < 7:
        raise SystemExit("This needs seven cores: one for the system, two for the server and four for the client")
    one, two = machine[1]["cpus"], machine[2]["cpus"]
    places = {ALONE: (1, one[:1]), THREADS: (2, one[:2]), CORES: (2, [one[0], two[0]]), SHARED: (2, one[:1])}
    if len(one) < 2:
        del places[THREADS]
    found = {f"{runtime}, {name}": (runtime, *place) for runtime in (BEFORE, "tokio") for name, place in places.items()}
    found[f"{BEFORE}, {AGAIN}"] = (BEFORE, *places[ALONE])
    for name in (THREADS, CORES):
        if name in places:
            found[f"{AFTER}, {name}"] = (AFTER, *places[name])
            found[f"ritsu, all on one worker, {name}"] = (measure.ONE, *places[name])
    return found, [core["cpus"][0] for core in machine[-4:]]


class Place:
    def __init__(self, server, client):
        self.cpus = server, client

    def place(self, _):
        return self.cpus


def count(pid):
    """Counts events of all threads of the server for one second inside the window, so after the warm-up."""
    wait = measure.LONG_WARM + 200
    return subprocess.Popen(["sudo", "perf", "stat", "-D", str(wait), "-x", ";", "-e", ",".join(EVENTS), "-p", str(pid),
                             "sleep", str(wait / 1000 + 1)],
                            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)


def counted(text, per_second):
    found = {}
    for line in text.splitlines():
        value, _, event, *_ = (*line.split(";"), "", "", "")
        name = event.partition(":")[0]
        if name in EVENTS and re.fullmatch(r"\d+", value):
            found[name] = int(value) / per_second
    return found


def run(options):
    options.out.mkdir(parents=True, exist_ok=True)
    machine = measure.cores()
    if options.shared:
        # Only to try the script on a small machine: the arms share its few cores.
        machine = (machine * 7)[:7]
    chosen, client = arms(machine)
    info = measure.describe() | {"commit": options.commit, "arms": chosen, "client": client, "shared": options.shared}
    (options.out / "machine.json").write_text(json.dumps(info, indent=1))
    if not options.shared and (reasons := measure.doubts(machine)):
        raise SystemExit(f"Not measured, because {' and '.join(reasons)}.")
    measure.build(False)
    baseline.build_prototypes([BEFORE, AFTER])
    failures = 0
    with open(options.out / "samples.csv", "w", newline="") as file:
        writer = csv.writer(file, lineterminator="\n")
        writer.writerow(("cell", "workers", "runtime", "round", "metric", "value"))
        for number in range(options.rounds + COUNTED):
            extra = number >= options.rounds
            for load, (rate, conns) in LOADS.items():
                names = [*chosen]
                turn = number % len(names)
                for name in names[turn:] + names[:turn]:
                    runtime, workers, cpus = chosen[name]
                    cell = {"workers": workers, "conns": conns, "load": rate, "mode": "plain", "noisy": 1}
                    try:
                        row = measure.sample(cell, runtime, Place(cpus, client), trace=count if extra else None)
                    except (defaults.Failure, subprocess.SubprocessError, OSError) as error:
                        failures += 1
                        print(f"FAILED {load}, {name}, round {number}: {error}", flush=True)
                        continue
                    if extra:
                        row = counted(row[1], row[0]["per_second"])
                    writer.writerows((load, 0, name, f"counters {number}" if extra else number, metric, f"{value:.6g}")
                                     for metric, value in row.items())
                    file.flush()
            print(f"Round {number + 1} is done", flush=True)
    info |= {"failures": failures, "steal_of_the_run": measure.describe()["steal_since_boot"]}
    (options.out / "machine.json").write_text(json.dumps(info, indent=1))
    (options.out / "report.md").write_text(report_text([options.out]))
    return int(failures > 0)


def result(jobs, load, name, metric):
    """The median ratio to one worker of the same runtime, and whether all jobs agree on a side."""
    base = f"{name.partition(', ')[0]}, {ALONE}"
    if name.startswith(("ritsu", AFTER)):
        base = f"{BEFORE}, {ALONE}"
    if name == base:
        return ""
    found = [measure.verdict(table, load, 0, name, base, metric) for table in jobs]
    ratios = [ratio for _, ratio in found if ratio is not None]
    if not ratios:
        return "no verdict"
    sides = {side for side, _ in found}
    text = {"better": "less", "worse": "more"}.get(sides.pop(), "open") if len(sides) == 1 else "open"
    if metric == "p999_us" and load.startswith("5,000/s"):
        text = "not judged"
    return f"{statistics.median(ratios):.2f} {text} ({'/'.join(f'{ratio:.2f}' for ratio in ratios)})"


def report_text(folders):
    lines = ["# What a second worker costs", ""]
    loaded = [(folder, json.loads((folder / "machine.json").read_text()), *measure.load(folder)) for folder in measure.measured(folders)]
    for kind in dict.fromkeys(info.get("processor", "unknown processor") for _, info, _, _ in loaded):
        chosen = [part for part in loaded if part[1].get("processor", "unknown processor") == kind]
        jobs = [table for _, _, table, _ in chosen]
        lines += [f"## {kind}", ""]
        for folder, info, table, _ in chosen:
            lines += measure.heading(folder, info, table)
            lines.append(f"  Idle states: {info.get('idle', 'unknown')}.")
        for load in LOADS:
            names = list(dict.fromkeys(place[2] for table in jobs for place in table if place[0] == load))
            parts = [part for table in jobs for place, values in table.items() if place[0] == load for part in values.get("together", {}).values()]
            lines += ["", f"### {load} connections", ""]
            if parts:
                lines += [f"Of the requests {statistics.median(parts):.0%} were sent less than 25 us after the one before.", ""]
            lines += ["Medians of the jobs, then the ratio to one worker of the same runtime. "
                      "Ritsu and the core with rule 1 are compared with one worker of the core without it.", "",
                      "| Arm | " + " | ".join(METRICS.values()) + " | " + " | ".join(f"{text.rpartition(',')[0] or text}, ratio" for text in METRICS.values()) + " | Spread of CPU between jobs | Samples that do not count |",
                      "| --- |" + " ---: |" * (2 * len(METRICS) + 2)]
            for name in names:
                values = {metric: [v for table in jobs if (v := measure.middle(table, (load, 0, name), metric)) is not None] for metric in METRICS}
                bad = sum(not ok for table in jobs for ok in table.get((load, 0, name), {}).get("counts", {}).values())
                cpu = values["cpu_us"]
                lines.append(f"| {name} | " + " | ".join(measure.show(statistics.median(v)) if v else "" for v in values.values()) + " | "
                             + " | ".join(result(jobs, load, name, metric) for metric in METRICS)
                             + f" | {(max(cpu) / min(cpu) - 1) * 100 if cpu else 0:.0f}% | {bad} |")
            lines += ["", "For each reply, from the extra rounds:", "", "| Arm | " + " | ".join(EVENTS) + " |", "| --- |" + " ---: |" * len(EVENTS)]
            for name in names:
                values = [extra.get((load, 0, name), {}) for _, _, _, extra in chosen]
                lines.append(f"| {name} | " + " | ".join(
                    measure.show(statistics.median(some)) if (some := [v[event] for v in values if event in v]) else "" for event in EVENTS) + " |")
        lines.append("")
    return "\n".join(lines) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("work", choices=("plan", "run", "report"))
    parser.add_argument("folders", nargs="*", type=Path)
    parser.add_argument("--out", type=Path, default=Path("multicore-results/second"))
    parser.add_argument("--rounds", type=int, default=ROUNDS)
    parser.add_argument("--shared", action="store_true", help="only try the script on a machine that is too small")
    parser.add_argument("--commit", default="unknown")
    options = parser.parse_args()
    if options.work == "run":
        return run(options)
    print("## A second worker: rules, fixed before the run\n\n" + PLAN if options.work == "plan" else report_text(options.folders))
    return 0


if __name__ == "__main__":
    sys.exit(main())
