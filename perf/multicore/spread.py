"""How the new core spreads a busy load over 8 and 12 workers, against the present core and Tokio.

    python3 perf/multicore/spread.py plan
    python3 perf/multicore/spread.py run --out DIR [--rounds N]
    python3 perf/multicore/spread.py report DIR...

Everything but the arms, the cells and the rule comes from measure.py.
"""
import argparse
import csv
import json
import os
import statistics
import subprocess
import sys
import time
from pathlib import Path

import measure
from measure import CORE, ONE, baseline, defaults

# ---- Fixed before the first run. Do not adjust it to a result. ----

ROUNDS, WORKERS, EQUAL = 10, (8, 12), 3
# The options after the @ are those of perf/baseline.py. 32 is what the core uses anyway.
TODAY, AGAIN, SHORTEST, SURPLUS = CORE, f"{CORE}@h32", f"{CORE}@s1", f"{CORE}@s4"
VARIANTS = (TODAY, AGAIN, SHORTEST, SURPLUS)
PRESENT = "ritsu"
REFERENCES = (PRESENT, "tokio")
ARMS = (PRESENT, "tokio", *VARIANTS)
BUSY, BLOCKED = "closed, 1,000", "closed, 1,000, one blocked worker"
CELLS = {BUSY: "plain", BLOCKED: "block"}
METRICS = {"mean_us": "mean, us", "p50_us": "p50, us", "p90_us": "p90, us", "p99_us": "p99, us", "p999_us": "p99.9, us",
           "per_second": "replies/s", "cpu_us": "CPU per reply, us", "client_busiest": "busiest CPU of the client"}
JUDGED = ("p99_us", "per_second", "cpu_us")
COUNTED = ("moves", "pushes", "pushes_contended", "locks", "contended", "offers", "shortest", "longest", "batches")
# A new way replaces today's with a p99 of this part of it and this part of its replies/s.
GAIN, KEEPS = 0.85, 0.98
# The commit before every worker got its own list of workers. Empty: that is not measured.
BEFORE_LISTS = ""
SPAWN = "spawn and join, every worker"
MINUTES = 40
PLAN = f"""- **Question.** Are p99 and replies/s with {' and '.join(map(str, WORKERS))} busy workers as good as those of the better one of the present core and Tokio?
- **Arms.** {', '.join(ARMS)}. @s1 gives a task to the shortest queue, @s4 moves only the surplus. @h32 is {CORE} once more.
- **Cells.** 1,000 connections of 64 bytes in a closed loop, as usual and with one worker blocked again and again. One accept task starts
  all connections, so with the new core and Tokio they always begin on one worker. The present core also runs with all of them kept on one
  worker. That is shown and never judged.
- **Machine, order and samples** as in measure.py: {ROUNDS} rounds, all arms in each, the order moves on by one. Another job takes the place of a refused one.
- **Ratios** within a round, the median of the rounds, for each job. An answer needs all jobs.
- **The measure** is the better one of the present core and Tokio in the usual cell, for p99 and for replies/s, each with {' and '.join(map(str, WORKERS))}
  workers. It is chosen from these two arms alone, by the medians of the rounds and then of the jobs, and printed first.
- **An arm meets the conditions** if in the usual cell p99 is at most {1 + EQUAL / 100} of its measure and replies/s are at least {1 - EQUAL / 100} of theirs.
- **All connections started on one worker** is the same cell for the new core and Tokio. There the measure is Tokio, with the same limits.
- **It replaces today's way** if p99 is at most {GAIN} of {TODAY}, replies/s are at least {KEEPS}, and p99 with one blocked worker is at most {1 + EQUAL / 100}.
- **No verdict** where {TODAY} differs from {AGAIN} by more than {EQUAL}% in that metric, or with fewer than {measure.FEWEST} rounds that count.
- Counters come from separate runs after the last round. No time is taken from them.
"""


def ratios(table, place, ours, theirs, metric):
    a, b = (table.get((*place, name), {}) for name in (ours, theirs))
    return [a[metric][n] / b[metric][n] for n in sorted(a.get(metric, {}).keys() & b.get(metric, {}).keys())
            if a["counts"][n] and b["counts"][n] and b[metric][n]]


def compare(table, place, ours, theirs, metric, duplicate=(AGAIN, TODAY)):
    """The ratio in one job, or nothing if the core differs from itself or too few rounds count."""
    pairs, itself = ratios(table, place, ours, theirs, metric), ratios(table, place, *duplicate, metric)
    if min(len(pairs), len(itself)) < measure.FEWEST or abs(statistics.median(itself) - 1) * 100 > EQUAL:
        return None
    return statistics.median(pairs)


def answer(jobs, wanted, duplicate=(AGAIN, TODAY)):
    """Whether every job keeps every limit. Each has place, arm, base, metric, and the lowest and highest ratio."""
    found = [(compare(table, *what, duplicate=duplicate), low, high) for table in jobs for *what, low, high in wanted]
    if any(ratio is not None and not low <= ratio <= high for ratio, low, high in found):
        return "no"
    return "no verdict" if not found or any(ratio is None for ratio, _, _ in found) else "yes"


def chosen(jobs, workers, metric):
    """The better one of the present core and Tokio in the usual cell, and the values of both. No other arm is read."""
    found = {}
    for name in REFERENCES:
        medians = []
        for table in jobs:
            row = table.get((BUSY, workers, name), {})
            values = [value for n, value in row.get(metric, {}).items() if row["counts"][n]]
            if len(values) < measure.FEWEST:
                return None, {}
            medians.append(statistics.median(values))
        if not medians:
            return None, {}
        found[name] = statistics.median(medians)
    return (max if metric in measure.HIGHER else min)(found, key=found.get), found


def keeps(jobs, arm, reference, duplicate=(AGAIN, TODAY)):
    """Whether p99 and replies/s are as good as those of the reference, a function of workers and metric."""
    wanted = []
    for w in WORKERS:
        for metric, low, high in (("p99_us", 0, 1 + EQUAL / 100), ("per_second", 1 - EQUAL / 100, float("inf"))):
            if not (base := reference(w, metric)):
                return "no verdict"
            wanted.append(((BUSY, w), arm, base, metric, low, high))
    return answer(jobs, wanted, duplicate)


def condition(jobs, arm, duplicate=(AGAIN, TODAY)):
    return keeps(jobs, arm, lambda workers, metric: chosen(jobs, workers, metric)[0], duplicate)


def one_start(jobs, arm, duplicate=(AGAIN, TODAY)):
    """All connections started on one worker. For Tokio and the new core that is the usual cell."""
    return keeps(jobs, arm, lambda workers, metric: "tokio", duplicate)


def replaces(jobs, arm):
    return answer(jobs, [((BUSY, w), arm, TODAY, *limit) for w in WORKERS for limit in (("p99_us", 0, GAIN), ("per_second", KEEPS, float("inf")))]
                  + [((BLOCKED, w), arm, TODAY, "p99_us", 0, 1 + EQUAL / 100) for w in WORKERS])


def setup(name, workers):
    return {"conns": 1000, "load": "closed", "mode": CELLS[name], "noisy": 1, "workers": workers}


def order(number, runtimes=ARMS):
    """Cell, arm and workers of every sample of a round."""
    cells = {BUSY: [*runtimes, ONE], BLOCKED: [*runtimes]}
    if BEFORE_LISTS and runtimes == ARMS:
        cells[SPAWN] = [TODAY, AGAIN, f"{CORE}+{BEFORE_LISTS}", "tokio"]
    for name, arms in cells.items():
        turn = number % len(arms)
        for workers in WORKERS:
            yield from ((name, arm, workers) for arm in arms[turn:] + arms[:turn])


def run(options):
    started = time.monotonic()
    options.out.mkdir(parents=True, exist_ok=True)
    places = measure.Set(options)
    if not options.shared and (reasons := measure.doubts(places.machine)):
        raise SystemExit(f"Not measured, because {' and '.join(reasons)}.")
    public = places.replacement is not None
    runtimes = measure.PUBLIC if public else ARMS
    info = measure.describe() | {"commit": options.commit, "arm": "candidate" if public else CORE, "toolchain": baseline.RUST,
                                 "arch": os.uname().machine, "arms": [*runtimes, ONE], "shared": options.shared,
                                 "pilot": os.getenv('ARM_MODE') == 'pilot',
                                 "placement": {w: dict(zip(("server", "client"), places.place(w))) for w in WORKERS}}
    (options.out / "machine.json").write_text(json.dumps(info, indent=1))
    if not public:
        measure.build(False)
        baseline.build_prototypes([CORE], counters=True)
        if BEFORE_LISTS:
            baseline.build_prototypes([f"{CORE}+{BEFORE_LISTS}"])
    from replacement_atomic import record
    binaries = {f'server/{arm}': measure.workload_program(places, 'server', 'ritsu' if arm == ONE else measure.program_of(arm))[-2]
                for arm in (*runtimes, ONE)}
    if BEFORE_LISTS and not public:
        binaries.update({f'bench/{arm}': baseline.program('bench', measure.program_of(arm))[-2]
                         for name, arm, _ in order(0) if name == SPAWN})
    record(options.out, baseline.RUST, binaries)
    info['atomic_arms'] = list(binaries)
    failures, longest = 0, 0.0
    with open(options.out / "samples.csv", "w", newline="") as file:
        writer = csv.writer(file, lineterminator="\n")
        writer.writerow(("cell", "workers", "runtime", "round", "metric", "value"))

        def store(name, workers, arm, number, row):
            writer.writerows((name, workers, arm, number, metric, f"{value:.6g}") for metric, value in row.items())
            file.flush()

        for number in range(options.rounds):
            begin = time.monotonic()
            if number and begin + longest > started + MINUTES * 60:
                print(f"The time is up after {number} complete rounds", flush=True)
                break
            for name, arm, workers in order(number, runtimes):
                try:
                    if name == SPAWN:
                        row = measure.small_sample(f"spawn-each-{workers}", workers, arm, places)
                    else:
                        row = measure.sample(setup(name, workers), arm, places)
                except (defaults.Failure, subprocess.SubprocessError, OSError) as error:
                    failures += 1
                    print(f"FAILED {name}, {workers} workers, {arm}, round {number}: {error}", flush=True)
                    continue
                store(name, workers, arm, number, row)
            longest = max(longest, time.monotonic() - begin)
            print(f"Round {number + 1}: {longest:.0f} s, {(time.monotonic() - started) / 60:.1f} min in all", flush=True)
        for name in (() if public else CELLS):
            for workers in WORKERS:
                for arm in (TODAY, SHORTEST, SURPLUS):
                    try:
                        _, counted, replies = measure.sample(setup(name, workers), arm, places, counters=True)
                    except (defaults.Failure, subprocess.SubprocessError, OSError) as error:
                        failures += 1
                        print(f"No counters for {name}, {workers} workers, {arm}: {error}", flush=True)
                        continue
                    store(name, workers, arm, "counters", {what: value / replies for what, value in counted.items()})
    info |= {"failures": failures, "minutes": round((time.monotonic() - started) / 60, 1), "steal_of_the_run": measure.describe().get("steal_since_boot", 0)}
    (options.out / "machine.json").write_text(json.dumps(info, indent=1))
    if not public:
        (options.out / "report.md").write_text(report_text([options.out]))
    return int(failures > 0)


def report_text(folders):
    lines = ["# Spreading a busy load", ""]
    loaded = [(folder, json.loads((folder / "machine.json").read_text()), *measure.load(folder)) for folder in measure.measured(folders)]
    jobs = [table for _, _, table, _ in loaded]
    for folder, info, table, _ in loaded:
        lines += measure.heading(folder, info, table)
    lines += ["", f"{len(jobs)} jobs. The rules want {measure.JOBS}.", "", "The measure, from the present core and Tokio alone:", "",
              "| Workers | Metric | " + " | ".join(REFERENCES) + " | Measure |", "| ---: | --- |" + " ---: |" * len(REFERENCES) + " --- |"]
    for workers in WORKERS:
        for metric in ("p99_us", "per_second"):
            name, values = chosen(jobs, workers, metric)
            lines.append(f"| {workers} | {METRICS[metric]} | " + " | ".join(measure.show(values.get(one)) for one in REFERENCES) + f" | {name or 'none'} |")
    lines += ["", "| Arm | Meets the conditions | All connections started on one worker, against Tokio | Replaces today's way |", "| --- | --- | --- | --- |"]
    lines += [f"| {arm} | {condition(jobs, arm)} | {one_start(jobs, arm)} | {replaces(jobs, arm) if arm in (SHORTEST, SURPLUS) else ''} |"
              for arm in (TODAY, SHORTEST, SURPLUS)]

    def table_of(name, workers, metrics, judged, bases):
        arms = [arm for arm in (*ARMS, ONE, f"{CORE}+{BEFORE_LISTS}") if any((name, workers, arm) in table for table in jobs)]
        heads = [f"{metrics[metric].rpartition(',')[0] or metrics[metric]} to {base}" for base in bases for metric in judged]
        yield from ["", f"### {name}, {workers} workers", "", "Medians of the jobs, then the ratio for each job. - is no verdict.", "",
                    "| Arm | " + " | ".join([*metrics.values(), *heads, "Samples that do not count"]) + " |",
                    "| --- |" + " ---: |" * (len(metrics) + len(heads) + 1)]
        for arm in arms:
            values = [[v for table in jobs if (v := measure.middle(table, (name, workers, arm), metric)) is not None] for metric in metrics]
            texts = [measure.show(statistics.median(v)) if v else "" for v in values]
            for base in bases:
                for metric in judged:
                    found = [compare(table, (name, workers), arm, base, metric) for table in jobs]
                    texts.append("" if arm == base else "/".join("-" if ratio is None else f"{ratio:.2f}" for ratio in found))
            bad = sum(not ok for table in jobs for ok in table.get((name, workers, arm), {}).get("counts", {}).values())
            yield f"| {arm} | " + " | ".join([*texts, str(bad)]) + " |"

    for name in CELLS:
        for workers in WORKERS:
            lines += table_of(name, workers, METRICS, JUDGED, (*REFERENCES, TODAY))
            lines += ["", "Counters for each reply, and the queues for each batch:", "",
                      "| Arm | " + " | ".join(COUNTED) + " |", "| --- |" + " ---: |" * len(COUNTED)]
            for arm in (TODAY, SHORTEST, SURPLUS):
                rows = [row for _, _, _, extra in loaded if (row := extra.get((name, workers, arm)))]
                texts = []
                for what in COUNTED:
                    found = [row[what] / (max(row["batches"], 1e-12) if what in ("shortest", "longest") else 1) for row in rows if what in row]
                    texts.append(f"{statistics.median(found):.3g}" if found else "")
                lines.append(f"| {arm} | " + " | ".join(texts) + " |")
    if BEFORE_LISTS:
        for workers in WORKERS:
            lines += table_of(SPAWN, workers, {"ns": "ns"}, ("ns",), (f"{CORE}+{BEFORE_LISTS}", "tokio"))
    return "\n".join(lines) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("work", choices=("plan", "run", "report"))
    parser.add_argument("folders", nargs="*", type=Path)
    parser.add_argument("--out", type=Path, default=Path("multicore-results/spread"))
    parser.add_argument("--rounds", type=int, default=ROUNDS)
    parser.add_argument("--shared", action="store_true", help="only try the script on a machine that is too small")
    parser.add_argument("--commit", default="unknown")
    options = parser.parse_args()
    if options.work == "run":
        return run(options)
    print("## Spreading a busy load: rules, fixed before the run\n\n" + PLAN if options.work == "plan" else report_text(options.folders))
    return 0


if __name__ == "__main__":
    sys.exit(main())
