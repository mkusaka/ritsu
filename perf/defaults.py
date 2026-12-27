"""Compare candidate defaults, such as worker backends and I/O drivers.

Runs one group of scenarios. Every round visits all variants of a scenario
before the next one starts, in an order that rotates by one each round. The
server and the load generator are separate processes on separate CPUs.

    python3 perf/defaults.py GROUP [--variants A,B,...] [--rounds N] [--quick] [--out DIR]
    python3 perf/defaults.py limits
    python3 perf/defaults.py judge DIR

GROUP is idle, throughput, skew, mixed or tasks. A variant is a label of
src/defaults_support.rs. The first one is the current default and the second
one the candidate. Limits prints what the candidate must meet. Judge applies
that to the artifacts of a workflow run, DIR/defaults-GROUP-HOST.

Tasks per worker are limited to the default capacity, and to more only with
5,000 connections. Raw samples go to
DIR/GROUP.csv, medians with spread to DIR/GROUP-summary.csv and paired
comparisons to DIR/GROUP-pairs.csv. All three are also printed. Exits with 1 if any
sample failed or timed out.
"""
import argparse
import csv
import os
from pathlib import Path
import queue
import resource
import statistics
import subprocess
import sys
import tempfile
import threading
import time

ROOT = Path(__file__).resolve().parent
BIN = ROOT / "target" / "release"
VARIANTS = "mutex,atomic-slots,tokio"
HOSTS = (1, 2)
DEFAULT_CAPACITY, LARGE_CAPACITY = 1024, 4096
SMALL, LARGE = 64, 16384
STEP_LIMIT = 90


def scenario(name, conns, load, payload=SMALL, mode="plain", timers="none", path="unix"):
    return dict(scenario=name, conns=conns, load=load, payload=payload,
                mode=mode, timers=timers, path=path)


GROUPS = {
    "idle": [
        scenario(f"idle-{timers}", conns, "idle", timers=timers)
        for timers, counts in [("none", (0, 1000, 5000)), ("far", (0, 5000)), ("tick", (0, 5000))]
        for conns in counts
    ],
    "throughput": [
        scenario("closed", conns, "closed", payload)
        for payload in (SMALL, LARGE) for conns in (1, 64, 1000, 5000)
    ] + [
        scenario("paced", conns, "20000") for conns in (64, 1000, 5000)
    ] + [
        # 64 connections for each sample keep local ports from running out.
        scenario("closed-tcp", 64, "closed", path="tcp"),
    ],
    "skew": [
        scenario("busy-100us", 64, "5000", mode="busy:100"),
        scenario("busy-1ms", 64, "5000", mode="busy:1000"),
        scenario("one-worker", 64, "closed", mode="one"),
        scenario("one-worker", 1000, "closed", mode="one"),
        scenario("one-worker-paced", 1000, "20000", mode="one"),
        scenario("one-worker-steal", 1000, "closed", mode="one-steal"),
        scenario("block-50ms", 64, "5000", mode="block:50"),
    ],
    "mixed": [
        scenario("mixed-closed", 64, "closed", mode="mixed"),
        # Two tasks for each connection and 100 timers have to fit the
        # default capacity of two workers.
        scenario("mixed-closed", 900, "closed", mode="mixed"),
        scenario("mixed-paced", 64, "10000", mode="mixed"),
        scenario("mixed-paced", 900, "10000", mode="mixed"),
    ],
}
KEYS = ["scenario", "conns", "payload", "load", "variant"]
LATENCIES = [f"{owner}{name}" for owner in ("", "owner0_", "owner1_")
             for name in ("samples", "p50_us", "p99_us", "p999_us", "max_us")]
METRICS = [
    "per_second", "conn_min", "conn_max", *LATENCIES,
    "server_cpu_ms", "cpu_us_per_reply", "voluntary", "forced", "threads", "rss_kib",
    "timers", "timer_p50_us", "timer_p99_us", "timer_max_us", "future_bytes", "polling", "host_steal",
]
# Lower is better except for these.
HIGHER = {"per_second", "conn_min"}
PAIRED = [
    "per_second", "conn_min", "p50_us", "p99_us", "p999_us", "max_us",
    "owner0_p50_us", "owner0_p99_us", "owner0_p999_us",
    "owner1_p50_us", "owner1_p99_us", "owner1_p999_us",
    "server_cpu_ms", "cpu_us_per_reply", "voluntary", "forced", "rss_kib",
    "timer_p99_us", "timer_max_us", "ns_per_task",
]


class Failure(Exception):
    pass


class Child:
    """A process whose output lines arrive with a time limit."""

    def __init__(self, cpus, *command):
        prefix = ["taskset", "-c", ",".join(map(str, cpus))] if cpus else []
        self.process = subprocess.Popen(
            [*prefix, *map(str, command)], stdin=subprocess.PIPE,
            stdout=subprocess.PIPE, text=True, bufsize=1)
        self.lines = queue.Queue()
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self):
        for line in self.process.stdout:
            self.lines.put(line.split())
        self.lines.put(None)

    def send(self, command):
        try:
            self.process.stdin.write(command + "\n")
            self.process.stdin.flush()
        except OSError as error:
            raise Failure(f"process is gone before {command}") from error

    def expect(self, word):
        """Return the next line that starts with word. Keep the others."""
        skipped = []
        deadline = time.monotonic() + STEP_LIMIT
        while True:
            try:
                line = self.lines.get(timeout=max(0, deadline - time.monotonic()))
            except queue.Empty:
                raise Failure(f"no {word} within {STEP_LIMIT} s") from None
            if line is None:
                raise Failure(f"process ended before {word}")
            if line and line[0] == word:
                return line[1:], skipped
            skipped.append(line)

    def close(self):
        self.process.kill()
        self.process.wait()


def cpu_sets():
    """Server and client CPUs. The server keeps one physical core's siblings."""
    if not sys.platform.startswith("linux"):
        return None, None
    allowed = sorted(os.sched_getaffinity(0))
    if len(allowed) < 4:
        raise SystemExit("need four CPUs to separate the server from its load")
    server = allowed[:2]
    text = Path(f"/sys/devices/system/cpu/cpu{allowed[0]}/topology/thread_siblings_list")
    if text.exists():
        siblings = []
        for part in text.read_text().strip().split(","):
            low, _, high = part.partition("-")
            siblings.extend(range(int(low), int(high or low) + 1))
        siblings = [cpu for cpu in siblings if cpu in allowed]
        if len(siblings) == 2:
            server = siblings
    return server, [cpu for cpu in allowed if cpu not in server][:2]


def host_ticks():
    if not sys.platform.startswith("linux"):
        return 0, 0
    fields = list(map(int, Path("/proc/stat").read_text().splitlines()[0].split()[1:9]))
    return sum(fields), fields[7]


def sample(case, variant, cpus, warm, window):
    with tempfile.TemporaryDirectory(prefix="ritsu-", dir="/tmp") as directory:
        path = "tcp" if case["path"] == "tcp" else f"{directory}/echo"
        children = []
        try:
            capacity = LARGE_CAPACITY if case["conns"] > 1000 else DEFAULT_CAPACITY
            server = Child(cpus[0], BIN / "defaults_server", variant, 2, capacity,
                           case["payload"], case["mode"], case["timers"], path)
            children.append(server)
            address, early = server.expect("listening")
            target = f"tcp:{address[0]}" if path == "tcp" else path
            if case["load"] == "idle":
                warm = max(warm, 1000)
            client = Child(cpus[1], BIN / "defaults_client", target, case["conns"],
                           case["payload"], case["load"], warm, window)
            children.append(client)
            client.expect("connected")
            server.send("noise")
            client.send("go")
            client.expect("begin")
            before = host_ticks()
            server.send("mark")
            first, extra = server.expect("mark")
            client.expect("end")
            server.send("mark")
            last, _ = server.expect("mark")
            after = host_ticks()
            _, results = client.expect("done")
            server.send("quit")
            row = decode(first, last, early + extra, results, window)
            total = after[0] - before[0]
            row["host_steal"] = (after[1] - before[1]) / total if total else 0
            return row
        finally:
            for child in children:
                child.close()


def decode(first, last, extra, results, window):
    # cpu voluntary forced threads rss, then "timers" count p50 p99 max
    delta = [int(b) - int(a) for a, b in zip(first[:3], last[:3])]
    row = dict(server_cpu_ms=delta[0] / 1e6, voluntary=delta[1], forced=delta[2],
               threads=int(last[3]), rss_kib=int(last[4]))
    row.update(zip(("timers", "timer_p50_us", "timer_p99_us", "timer_max_us"),
                   map(int, last[6:])))
    row["future_bytes"] = next((int(line[1]) for line in extra if line[0] == "future"), 0)
    row["polling"] = next((int(line[1]) for line in extra if line[0] == "polling"), 0)
    for line in results:
        if line[0] == "replies":
            replies = int(line[1])
            row["per_second"] = replies * 1000 / window
            row["conn_min"], row["conn_max"] = int(line[2]), int(line[3])
            row["cpu_us_per_reply"] = delta[0] / 1000 / replies if replies else 0
        elif line[0] == "latency":
            owner = "" if line[1] == "all" else line[1] + "_"
            for name, value in zip(("samples", "p50_us", "p99_us", "p999_us", "max_us"), line[2:]):
                row[owner + name] = float(value)
    return row


def table(path, fields, rows):
    with open(path, "w", newline="") as file:
        writer = csv.DictWriter(file, fields)
        writer.writeheader()
        writer.writerows(rows)
    print(f"--- {path.name}")
    print(path.read_text(), flush=True)


def spread(values):
    values = sorted(values)
    middle = statistics.median(values)
    low, _, high = statistics.quantiles(values, n=4, method="inclusive") if len(values) > 1 else (middle,) * 3
    return dict(rounds=len(values), median=middle, q1=low, q3=high, min=values[0], max=values[-1])


def pairs(variants):
    """Every variant against each one named before it."""
    return [(f"{new} against {old}", new, old)
            for i, old in enumerate(variants) for new in variants[i + 1:]]


def summarize(out, group, rows, keys, metrics, variants):
    """Medians for each cell, then candidate against current within each round."""
    cells = {}
    for row in rows:
        cells.setdefault(tuple(row[k] for k in keys), {})[row["round"]] = row
    summary = []
    for key, rounds in cells.items():
        for metric in metrics:
            values = [r[metric] for r in rounds.values() if metric in r]
            if any(values):
                shown = {k: v if k == "rounds" else f"{v:.6g}" for k, v in spread(values).items()}
                summary.append(dict(zip(keys, key), metric=metric, **shown))
    table(out / f"{group}-summary.csv",
          [*keys, "metric", "rounds", "median", "q1", "q3", "min", "max"], summary)
    ratios = []
    for scene in dict.fromkeys(key[:-1] for key in cells):
        for name, candidate, current in pairs(variants):
            new, old = cells.get((*scene, candidate), {}), cells.get((*scene, current), {})
            for metric in metrics:
                if metric not in PAIRED:
                    continue
                both = [(new[i][metric], old[i][metric]) for i in sorted(new.keys() & old.keys())
                        if metric in new[i] and metric in old[i]]
                if not any(a or b for a, b in both):
                    continue
                # A zero on one side still counts here, though it has no ratio.
                gains = [b - a if metric not in HIGHER else a - b for a, b in both]
                change = statistics.median(a - b for a, b in both)
                values = [a / b for a, b in both if b]
                shown = spread(values) if values else None
                ratios.append(dict(
                    zip(keys, scene), decision=name, metric=metric, rounds=len(both),
                    better=sum(g > 0 for g in gains), worse=sum(g < 0 for g in gains),
                    change=f"{change:.6g}",
                    **{k: f"{shown[v]:.3f}" if shown else "" for k, v in
                       (("ratio", "median"), ("low", "min"), ("high", "max"))}))
    table(out / f"{group}-pairs.csv",
          [*keys[:-1], "decision", "metric", "rounds", "better", "worse",
           "change", "ratio", "low", "high"], ratios)


def sockets(group, options, out):
    cpus = cpu_sets()
    print(f"server CPUs {cpus[0]}, client CPUs {cpus[1]}", flush=True)
    rows, failures = [], []
    for case in GROUPS[group]:
        for number in range(options.rounds):
            turn = number % len(options.variants)
            for variant in options.variants[turn:] + options.variants[:turn]:
                head = {k: case[k] for k in KEYS if k in case} | dict(variant=variant, round=number)
                try:
                    rows.append(head | sample(case, variant, cpus, options.warm, options.window))
                except Failure as error:
                    failures.append(f"{head}: {error}")
                    print("FAILED", failures[-1], flush=True)
    table(out / f"{group}.csv", [*KEYS, "round", *METRICS], rows)
    summarize(out, group, rows, KEYS, METRICS, options.variants)
    return failures


def tasks(options, out):
    """Spawn cost and memory run in one process each and rotate inside."""
    cpus = cpu_sets()
    prefix = ["taskset", "-c", ",".join(map(str, cpus[0]))] if cpus[0] else []
    failures = []
    for name, args in [("memory", options.variants),
                       ("spawn", [str(options.rounds), *options.variants])]:
        try:
            result = subprocess.run([*prefix, str(BIN / f"defaults_{name}"), *args],
                                    stdout=subprocess.PIPE, text=True, timeout=900)
        except subprocess.TimeoutExpired:
            failures.append(f"defaults_{name}: timeout")
            continue
        if result.returncode:
            failures.append(f"defaults_{name}: exit {result.returncode}")
        (out / f"{name}.csv").write_text(result.stdout)
        print(f"--- {name}.csv\n{result.stdout}", flush=True)
        if name == "spawn":
            rows = list(csv.DictReader(result.stdout.splitlines()))
            for row in rows:
                row["ns_per_task"] = float(row["ns_per_task"])
            summarize(out, "spawn", rows, ["capture", "place", "body", "variant"],
                      ["ns_per_task"], options.variants)
    return failures


# The limits for both questions, fixed before the first run on 2026-12-27. Do
# not adjust them to a result. The fields are scenarios, metric, allowed change
# and its unit.
LIMITS = [
    (("idle-none", "idle-far"), "server_cpu_ms", 1, "ms"),
    (("idle-none", "idle-far"), "voluntary", 20, "switches"),
    (("idle-tick",), "server_cpu_ms", 10, "%"),
    (("idle-tick",), "timer_p99_us", 10, "%"),
    (("paced", "mixed-paced"), "p99_us", 10, "%"),
    (("paced", "mixed-paced"), "p999_us", 10, "%"),
    (("paced", "mixed-paced"), "cpu_us_per_reply", 10, "%"),
    (("closed", "closed-tcp"), "conn_min", 10, "%"),
    (("busy-100us", "busy-1ms"), "owner0_p99_us", 25, "%"),
    (("busy-100us", "busy-1ms", "block-50ms"), "owner1_p99_us", 10, "%"),
    (("spawn",), "ns_per_task", 10, "%"),
]
GAIN = 10
GAIN_CAPTURES = ("0", "1024")
RULE = f"""A limit is broken if, on every host, at least 4 of 5 rounds are worse and the median
is beyond the limit. The candidate also needs a gain of {GAIN}% in the time per
spawned task, in at least 4 of 5 rounds on every host, for more than half of the
cells with captures of {" and ".join(GAIN_CAPTURES)} bytes. Medians are of ratios or
differences within a round. One broken limit keeps the current default."""


def limits():
    print("## Limits, fixed before the run\n")
    print("| Scenarios | Metric | Worse by at most |\n| --- | --- | ---: |")
    for scenes, metric, allowed, unit in LIMITS:
        print(f"| {', '.join(scenes)} | {metric} | {allowed} {unit} |")
    print(f"\n{RULE}")


def often(count, rounds):
    return count >= 4 and 5 * count >= 4 * rounds


def beyond(row, metric, allowed, unit):
    """Whether one host is over the limit. None stands for zero on both sides."""
    if row is None or not often(int(row["worse"]), int(row["rounds"])):
        return False
    if unit != "%":
        return float(row["change"]) > allowed
    if not row["ratio"]:
        return True
    ratio = float(row["ratio"])
    return ratio < 1 - allowed / 100 if metric in HIGHER else ratio > 1 + allowed / 100


def describe(row):
    if row is None:
        return "zero"
    value = f"{row['ratio']}x" if row["ratio"] else row["change"]
    return f"{value}, {row['worse']} of {row['rounds']} worse"


def judge(root, variants):
    """Apply the limits to all artifacts. Missing data is an error."""
    decision = pairs(variants)[0][0]
    found = {}
    for group in [*GROUPS, "tasks"]:
        for host in HOSTS:
            name = "spawn" if group == "tasks" else group
            with open(root / f"defaults-{group}-{host}" / f"{name}-pairs.csv", newline="") as file:
                for row in csv.DictReader(file):
                    if row["decision"] != decision:
                        continue
                    cell = ("spawn", row["capture"], row["place"], row["body"]) \
                        if group == "tasks" else (row["scenario"], row["conns"], row["payload"])
                    found[cell, row["metric"], host] = row
    cells = [(c["scenario"], str(c["conns"]), str(c["payload"])) for g in GROUPS.values() for c in g]
    cells += [("spawn", capture, place, body) for capture in ("0", "1024", "4096")
              for place in ("outside", "inside") for body in ("ready", "yield")]
    print(f"## {decision}\n")
    print("| Cell | Metric | Limit | " + " | ".join(f"Host {h}" for h in HOSTS) + " | Result |")
    print("| --- | --- | ---: |" + " --- |" * (len(HOSTS) + 1))
    broken = 0
    for scenes, metric, allowed, unit in LIMITS:
        for cell in cells:
            if cell[0] not in scenes:
                continue
            rows = [found.get((cell, metric, host)) for host in HOSTS]
            if None in rows and cell[0] not in ("idle-none", "idle-far"):
                raise SystemExit(f"no {metric} for {cell}")
            over = [beyond(row, metric, allowed, unit) for row in rows]
            broken += all(over)
            result = "**broken**" if all(over) else "one host over" if any(over) else "met"
            print(f"| {' '.join(cell)} | {metric} | {allowed} {unit} | "
                  + " | ".join(map(describe, rows)) + f" | {result} |")
    spawns = [cell for cell in cells if cell[0] == "spawn" and cell[1] in GAIN_CAPTURES]
    gains = sum(all(
        often(int(row["better"]), int(row["rounds"])) and float(row["ratio"]) <= 1 - GAIN / 100
        for row in (found[cell, "ns_per_task", host] for host in HOSTS)) for cell in spawns)
    print(f"\nBroken limits: {broken}. Cells with the gain: {gains} of {len(spawns)}.")
    passed = not broken and 2 * gains > len(spawns)
    print("**The candidate " + ("meets the rule.**" if passed else "does not meet the rule.**"))


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("group", choices=[*GROUPS, "tasks", "limits", "judge"])
    parser.add_argument("root", nargs="?", type=Path, help="artifacts to judge")
    parser.add_argument("--variants", default=VARIANTS, help="labels separated by commas")
    parser.add_argument("--rounds", type=int, default=5)
    parser.add_argument("--warm", type=int, default=500, help="milliseconds")
    parser.add_argument("--window", type=int, default=2000, help="milliseconds")
    parser.add_argument("--quick", action="store_true", help="one short round")
    parser.add_argument("--out", type=Path, default=Path("defaults-results"))
    options = parser.parse_args()
    options.variants = options.variants.split(",")
    if len(set(options.variants)) != len(options.variants) or len(options.variants) < 2:
        parser.error("need two or more different variants")
    if options.group == "limits":
        return limits()
    if options.group == "judge":
        if options.root is None:
            parser.error("judge needs a directory")
        return judge(options.root, options.variants)
    if options.quick:
        options.rounds, options.warm, options.window = 1, 200, 500
    if options.rounds < 1 or options.window < 1:
        parser.error("rounds and window must be positive")
    options.out.mkdir(parents=True, exist_ok=True)
    soft, hard = resource.getrlimit(resource.RLIMIT_NOFILE)
    if soft != resource.RLIM_INFINITY and soft < 16384:
        try:
            resource.setrlimit(resource.RLIMIT_NOFILE, (16384, hard))
        except (OSError, ValueError):
            raise SystemExit(f"need 16384 descriptors, the limit is {soft}")
    start = time.monotonic()
    failures = tasks(options, options.out) if options.group == "tasks" else \
        sockets(options.group, options, options.out)
    print(f"{options.group}: {time.monotonic() - start:.0f} s, {len(failures)} failures")
    for failure in failures:
        print("FAILED", failure)
    sys.exit(bool(failures))


if __name__ == "__main__":
    main()
