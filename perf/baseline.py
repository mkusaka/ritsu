"""One baseline of Ritsu against Tokio, smol and Go.

    python3 perf/baseline.py counts [--out DIR]
    python3 perf/baseline.py tighten FILE
    python3 perf/baseline.py micro|echo|skew [--host N] [--rounds N] [--out DIR]
    python3 perf/baseline.py plan
    python3 perf/baseline.py report DIR [--csv FILE]

Counts are allocations, live bytes, sizes, system calls, instructions and the size of the
smallest program. They do not depend on the load of the machine. On Linux,
Ritsu's are checked against baseline/limits.csv. Exits with 1 if one of them
grew. System calls need Linux and strace, instructions need valgrind.

Elsewhere the numbers are only printed. The standard library of macOS allocates
each mutex on its first use and that of Linux does not, so they differ.

To lower limits after an improvement, edit the lines of limits.csv, or run tighten
with the counts.csv of a Linux run. It never raises a limit. To accept a larger
number, edit its limit in the same commit and say why. A new
compiler can change the size of a future without any change in the source.

The other groups measure time and need a quiet Linux host with four CPUs. Plan
prints the scenarios and the rules, which were fixed before the first run.
Report joins the raw samples of all hosts, DIR/baseline-GROUP-HOST/GROUP.csv.
"""
import argparse
from collections import Counter
import csv
import json
import math
import os
import platform
from pathlib import Path
import re
import resource
import shutil
import socket
import statistics
import subprocess
import sys
import tempfile
import time

import defaults
from socket_calls import counts as strace_counts

ROOT = Path(__file__).resolve().parent
HOME = ROOT / "baseline"
RELEASE = HOME / "target" / "release"
LIMITS = HOME / "limits.csv"
RUST = os.environ.get("BASELINE_RUST", "1.101.0")
RUNTIMES = ("ritsu", "tokio", "smol", "go")
RUST_RUNTIMES = RUNTIMES[:3]
# Variants of the prototype in crates/ritsu-core-proto and their features. Each is the
# same source, built into a directory of its own. Name them with --runtimes. A suffix as in
# proto@2000 sets how often a worker looks at the others, in microseconds. b64 sets the most
# events of one wait and h8 the most tasks that move at once, as in proto-lazy@b64:h8.
# l0 leaves the queues of busy workers uneven. Any runtime takes w1 for one worker and c1 for a
# server on one CPU, as in tokio@w1, to tell what a second worker or CPU costs. A commit after a
# plus sign takes the prototype of that commit, as in proto-lazy+9f616ee3@w1, beside the present one.
PROTOTYPES = {name: name for name in (
    "proto", "proto-lazy", "proto-lazy-slot")}
ADAPTIVE = "proto-lazy-adaptive"
HOLD_ARMS = {ADAPTIVE: "8", f"{ADAPTIVE}-h16": "16", f"{ADAPTIVE}-h100": "100"}
PROTOTYPES.update(dict.fromkeys(HOLD_ARMS, "proto-lazy,ritsu-core-proto/adaptive-lookout"))
SHARDS = "proto-lazy-shards"
YIELD = "proto-lazy-yield"
FEW = "proto-lazy-few"
FEW_SHARDS = "proto-lazy-few-shards"
CANDIDATE = "proto-candidate"
CANDIDATES = {CANDIDATE: "shared", f"{CANDIDATE}-owned": "owned"}
PROTOTYPES.update(dict.fromkeys(CANDIDATES, "proto-candidate"))
# First parent of the earlier-confirmation merge; both layouts keep the same hold.
CONFIRMATION_BASE = "ae5e709dd364514f16b880b2e687ff364db9180375717104c9054509438e9949"
CONFIRMATION_FIXED = "proto-lazy"
CONFIRMATION_ARMS = (CONFIRMATION_FIXED, CANDIDATE, f"{CANDIDATE}+{CONFIRMATION_BASE}", f"{CANDIDATE}@h32")
CONFIRMATION_CELLS = "blocked-worker(-first|-series)?|busy-worker(-paced)?|single-5000(-64)?"
PROTOTYPES[FEW] = "proto-lazy,ritsu-core-proto/few-cpus"
PROTOTYPES[FEW_SHARDS] = "proto-shards,ritsu-core-proto/few-cpus"
PROTOTYPES[ADAPTIVE] = PROTOTYPES[SHARDS] = "proto-shards"
PROTOTYPES[YIELD] = "proto-lazy,ritsu-core-proto/one-cpu-yield"
REQUEST = b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n"
FRAME = bytes(64)
LINUX = sys.platform.startswith("linux")


def run(*command, **options):
    return subprocess.run(list(map(str, command)), check=True, text=True,
                          stdout=subprocess.PIPE, **options).stdout


def build():
    cargo = ("cargo", f"+{RUST}")
    run(*cargo, "build", "--locked", "--release", "--bins", cwd=HOME)
    run("go", "build", "-o", RELEASE / "baseline-go", ".", cwd=HOME / "go")


def is_prototype(runtime):
    return runtime.partition("@")[0].partition("+")[0] in PROTOTYPES


def is_adaptive(runtime):
    # Pinned controls still use calls when their configured lookout is enabled.
    return runtime.partition("@")[0].partition("+")[0] in (SHARDS, FEW_SHARDS, *CANDIDATES, *HOLD_ARMS)


def prototype_build(name):
    variant, sep, commit = name.partition("+")
    if variant in CANDIDATES:
        return CANDIDATE + sep + commit
    return ADAPTIVE + sep + commit if variant == SHARDS else name


TRACE_BUILD = HOME / "target" / "quota-trace"


def built(name, counters=False, trace=False):
    """Where the programs of a prototype are built."""
    return (TRACE_BUILD if trace else HOME / "target") / (prototype_build(name) + "-counters" * counters)


def placed(runtime, cpus):
    """The CPUs and the workers of a server, after the options w and c of its name."""
    options = {part[0]: int(part[1:]) for part in runtime.partition("@")[2].split(":") if part[:1] in ("w", "c") and part}
    return (cpus[:options["c"]] if cpus and "c" in options else cpus), options.get("w", WORKERS)


def build_prototypes(runtimes, counters=False, trace=False):
    for name in dict.fromkeys(prototype_build(name.partition("@")[0]) for name in runtimes):
        if not is_prototype(name):
            continue
        variant, _, commit = name.partition("+")
        home = HOME
        if commit:
            if variant in HOLD_ARMS and variant != ADAPTIVE:
                raise SystemExit("hold trial variants use the current source")
            # The historical confirmation core predates the quota help probe; build it with the current fixture.
            source = "perf/baseline/src"
            confirmation = variant == CANDIDATE and commit == CONFIRMATION_BASE
            manifests = ("perf/baseline/Cargo.toml", "perf/baseline/Cargo.lock")
            run("git", "diff", "--exit-code", commit, "HEAD", "--", *manifests,
                *((source,) if not confirmation else ()), cwd=ROOT.parent)
            tree = HOME / "target" / "at" / commit
            tree.mkdir(parents=True, exist_ok=True)
            archive = subprocess.run(["git", "archive", commit], cwd=ROOT.parent, check=True, stdout=subprocess.PIPE).stdout
            subprocess.run(["tar", "-x", "-C", str(tree)], input=archive, check=True)
            home = tree / "perf" / "baseline"
            if confirmation:
                run("git", "diff", "--exit-code", "HEAD", "--", source, cwd=ROOT.parent)
                shutil.rmtree(home / "src")
                archive = subprocess.run(["git", "archive", "HEAD", source], cwd=ROOT.parent,
                                         check=True, stdout=subprocess.PIPE).stdout
                subprocess.run(["tar", "-x", "-C", str(tree)], input=archive, check=True)
        features = PROTOTYPES[variant] + (",proto-counters" if counters else "") + (",quota-trace" if trace else "")
        env = os.environ.copy()
        env.pop("RITSU_TRIAL_LOOKOUT_HOLD", None)
        if variant in HOLD_ARMS and not commit:
            env["RITSU_TRIAL_LOOKOUT_HOLD"] = HOLD_ARMS[variant]
        bins = ["--bin", "server"] if trace else ["--bins"]
        run("cargo", f"+{RUST}", "build", "--locked", "--release", *bins, "--features", features,
            "--target-dir", built(name, counters, trace), cwd=home, env=env)


def program(kind, runtime, counters=False, trace=False):
    """The command that starts one runtime."""
    name, _, options = runtime.partition("@")
    if name == "go":
        return [RELEASE / "baseline-go", kind]
    if is_prototype(runtime):
        names = {"b": "PROTO_BATCH", "h": "PROTO_HAUL", "l": "PROTO_LEVEL", "s": "PROTO_SPREAD"}
        settings = [f"{names[part[0]]}={part[1:]}" if part[0] in names else f"PROTO_WATCH_US={part}"
                    for part in options.split(":") if part and part != "again" and part[0] not in "wc"]
        variant = name.partition("+")[0]
        if variant in (SHARDS, FEW_SHARDS):
            settings.append("PROTO_OWN_EVENT_QUEUES=1")
        if variant in CANDIDATES:
            settings.append(f"PROTO_CANDIDATE_LAYOUT={CANDIDATES[variant]}")
        command = [built(name, counters, trace) / "release" / kind, "proto"]
        return ["env", *settings, *command] if settings else command
    return [(TRACE_BUILD / "release" if trace else RELEASE) / kind, name]


def allocations():
    """Rows of metric, runtime and value."""
    lines = []
    for work in (["spawn"], ["wake"], ["message"], ["http"], ["websocket"],
                 ["size"],
                 ["memory", "ritsu"], ["memory", "ritsu-local"],
                 ["memory", "tokio"], ["memory", "smol"]):
        lines += run(RELEASE / "counts", *work, timeout=600).splitlines()
    lines += run(RELEASE / "baseline-go", "counts", timeout=600).splitlines()
    return [(metric, runtime, float(value)) for metric, runtime, value in csv.reader(lines)]


# Without a pause, the next request sometimes arrives before the server waits
# for it. The number of waits then depends on the timing.
PAUSE = 0.002


def talk(address, message, count):
    """Send a request to an idle server, wait for its reply and repeat."""
    with socket.create_connection(address) as peer:
        peer.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        for _ in range(count):
            time.sleep(PAUSE)
            peer.sendall(message)
            reply = b""
            while not (reply.endswith(b"hello") if message is REQUEST else len(reply) == len(message)):
                piece = peer.recv(4096)
                if not piece:
                    raise RuntimeError("the server closed a connection")
                reply += piece


def knock(address, count):
    """Open a connection, end it and wait until the server has closed it."""
    for _ in range(count):
        time.sleep(PAUSE)
        with socket.create_connection(address) as peer:
            peer.shutdown(socket.SHUT_WR)
            if peer.recv(1):
                raise RuntimeError("unexpected data")


def traced(runtime, work, count, *, probe=None, cpus=()):
    """Calls of a whole process that did the work `count` times."""
    with tempfile.TemporaryDirectory() as directory:
        output = Path(directory) / "counts"
        prefix = ["taskset", "-c", ",".join(map(str, cpus))] if cpus else []
        command = [*prefix, "strace", "-f", "-qq", "-c", "-o", output, *(probe or program("probe", runtime)), work, count]
        with subprocess.Popen(list(map(str, command)), text=True, stdin=subprocess.PIPE,
                              stdout=subprocess.PIPE) as process:
            if work in ("echo", "http", "accept"):
                host, port = process.stdout.readline().strip().split(":")
                address = host, int(port)
                if work == "accept":
                    knock(address, count)
                else:
                    talk(address, REQUEST if work == "http" else FRAME, count)
            process.stdin.close()
            if process.wait(timeout=120):
                raise RuntimeError(f"{runtime} {work} exited with {process.returncode}")
        return {name: calls for name, (calls, _) in strace_counts(output).items()}


# The pause between two wakes in the probe itself.
OWN = {"wake": {"clock_nanosleep", "nanosleep"}}
WORK = {"http": "http_request", "echo": "echo_request", "accept": "accepted_connection",
        "sleep": "sleep_1ms", "wake": "wake_from_outside"}


def system_calls(runtimes=RUNTIMES):
    """Median of three differences between N and 2N operations."""
    rows, details = [], []
    for work, metric in WORK.items():
        for runtime in runtimes:
            if work == "http" and runtime != "ritsu" or work == "wake" and runtime == "go":
                continue
            n = 500
            rounds = []
            for _ in range(3):
                once, twice = traced(runtime, work, n), traced(runtime, work, 2 * n)
                rounds.append({name: (twice.get(name, 0) - once.get(name, 0)) / n
                               for name in once.keys() | twice.keys()
                               if name not in OWN.get(work, ())})
            totals = [sum(calls.values()) for calls in rounds]
            rows.append((f"system_calls/{metric}", runtime, statistics.median(totals)))
            names = {name for calls in rounds for name in calls}
            parts = {name: statistics.median(calls.get(name, 0) for calls in rounds) for name in names}
            text = ", ".join(f"{name} {value:.2f}" for name, value in
                             sorted(parts.items(), key=lambda part: -part[1]) if value >= 0.01)
            details.append((metric, runtime, f"{min(totals):.2f} to {max(totals):.2f}", text))
    return rows, details


# Work of one worker that takes the same number of instructions each time. A reply of the echo
# server does not: it varied by 3%, see docs/zero-cost-checks.md.
OPERATIONS = {"spawn_and_join": "spawn-1", "turn_after_a_wake": "yield-1",
              "uncontended_lock": "lock", "channel_message": "channel-1-1"}


def instruction_counts(runtime):
    """Instructions outside of the kernel: the difference between N and 2N operations, divided by N."""
    n, rows = 10_000, []
    for operation, test in OPERATIONS.items():
        totals = []
        for count in (n, 2 * n):
            with tempfile.TemporaryDirectory() as directory:
                out = Path(directory) / "out"
                run("valgrind", "-q", "--tool=callgrind", f"--callgrind-out-file={out}",
                    RELEASE / "bench", runtime, "inside", test, 1, 1, env=os.environ | {"BENCH_COUNT": str(count)})
                totals.append(int(re.search(r"^(?:summary|totals): (\d+)", out.read_text(), re.M)[1]))
        rows.append((f"instructions/{operation}", runtime, (totals[1] - totals[0]) / n))
    return rows


def programs():
    """Stripped size with the default release profile and one made for size."""
    rows = []
    for name in RUST_RUNTIMES:
        run("cargo", f"+{RUST}", "build", "--locked", "--release", "-p", f"small-{name}",
            cwd=HOME, env=os.environ | {"CARGO_PROFILE_RELEASE_STRIP": "true",
                                        "CARGO_TARGET_DIR": str(HOME / "target" / "stripped")})
        run("cargo", f"+{RUST}", "build", "--locked", "--profile", "small", "-p", f"small-{name}", cwd=HOME)
        for profile, path in [("release", "stripped/release"), ("size", "small")]:
            size = (HOME / "target" / path / f"small-{name}").stat().st_size
            rows.append((f"smallest_program/{profile}/bytes", name, size))
    return rows


def show(value):
    return "" if value is None else f"{value:,.0f}" if value >= 100 else f"{value:.2f}".rstrip("0").rstrip(".")


def limit_for(metric, value):
    """A limit with room for noise, but not for one more call or allocation."""
    if metric.startswith("smallest_program/"):
        return None
    if metric.startswith("future/"):
        return value
    if metric.startswith("system_calls/"):
        return math.ceil(10 * value + 5) / 10
    if metric.startswith("instructions/"):
        return math.ceil(10 * value * 1.01) / 10
    if metric.endswith("/bytes"):
        return math.ceil(value * 1.005 + 0.5)
    return math.ceil(10 * value + 1) / 10


def read_limits():
    with open(LIMITS, newline="") as file:
        return {row["metric"]: float(row["limit"]) for row in csv.DictReader(file)}


def tighten(path):
    limits = read_limits()
    with open(path, newline="") as file:
        for row in csv.DictReader(file):
            limit = limit_for(row["metric"], float(row["value"]))
            if row["runtime"] == "ritsu" and limit is not None:
                limits[row["metric"]] = min(limit, limits.get(row["metric"], limit))
    with open(LIMITS, "w", newline="") as file:
        writer = csv.writer(file, lineterminator="\n")
        writer.writerow(("metric", "limit"))
        writer.writerows((metric, f"{limit:.10g}") for metric, limit in limits.items())


def check(rows):
    """Print every metric beside its limit. Return the broken ones."""
    limits = read_limits()
    table = {}
    for metric, runtime, value in rows:
        table.setdefault(metric, {})[runtime] = value
    broken, loose = [], []
    print("\n| Count | " + " | ".join(RUNTIMES) + " | Limit for ritsu |")
    print("| --- |" + " ---: |" * (len(RUNTIMES) + 1))
    for metric, values in table.items():
        limit, value = limits.pop(metric, None), values.get("ritsu")
        if ARM and metric.startswith("instructions/"):
            limit = None  # The legacy Callgrind limits were qualified on x86-64 only.
        over = limit is not None and value > limit
        if over:
            broken.append(f"{metric} is {value:.3f}, over its limit of {limit}")
        lower = limit_for(metric, value) if value is not None and limit is not None else None
        if LINUX and lower is not None and lower < 0.98 * limit:
            loose.append(f"{metric},{lower:.10g}")
        note = "none" if limit is None else f"**{show(limit)}, broken**" if over else show(limit)
        print(f"| {metric} | " + " | ".join(show(values.get(name)) for name in RUNTIMES) + f" | {note} |")
    for metric in limits:
        broken.append(f"{metric} has a limit but was not measured")
    if loose:
        print("\nThese lines of limits.csv can be lowered:\n\n```\n" + "\n".join(loose) + "\n```")
    return broken if LINUX else []


def counts(options):
    build()
    rows, details = allocations(), []
    if LINUX:
        found, details = system_calls()
        rows += found
        rows += instruction_counts("ritsu")
    rows += programs()
    options.out.mkdir(parents=True, exist_ok=True)
    with open(options.out / "counts.csv", "w", newline="") as file:
        writer = csv.writer(file)
        writer.writerow(("metric", "runtime", "value"))
        writer.writerows((metric, runtime, f"{value:.3f}") for metric, runtime, value in rows)
    broken = check(rows)
    if details:
        print("\n| System calls per operation | Runtime | Three rounds | Medians |\n| --- | --- | --- | --- |")
        for line in details:
            print("| " + " | ".join(line) + " |")
    if LINUX:
        # The new core still changes, so it has no limit, and this suite does not run for its changes.
        # So it must not fail here either. The same program with one feature more.
        try:
            run("cargo", f"+{RUST}", "build", "--locked", "--release", "--bin", "bench", "--features", "proto", cwd=HOME)
            found = instruction_counts("proto")
        except subprocess.CalledProcessError as error:
            print(f"\nThe new core was not counted: {error}")
        else:
            print("\n| The new core, without a limit | Instructions |\n| --- | ---: |")
            for metric, _, value in found:
                print(f"| {metric} | {show(value)} |")
    for line in broken:
        print(f"\nFAILED: {line}")
    return bool(broken)


# ---- Time. Fixed before the first run. Do not adjust it to a result. ----

WORKERS = 2
WINDOW, WARM = 2000, 500
PACED_WINDOW = WINDOW
MICRO_WINDOW = 200
HOSTS = (1, 2, 3)
CLEAR, NOISY = 5, 10
SMALL, LARGE = 64, 16384
# Name, place, test, workers and runtimes. A goroutine always starts on a Go
# thread, so there is no spawn from outside. With one worker, Go stands in for a
# local executor, although its goroutines may move and may be preempted.
MICRO = [
    ("spawn-outside-1", "outside", "spawn-1", 2, RUST_RUNTIMES),
    ("spawn-outside-1000", "outside", "spawn-1000", 2, RUST_RUNTIMES),
    ("spawn-inside-1", "inside", "spawn-1", 2, RUNTIMES),
    ("spawn-inside-1000", "inside", "spawn-1000", 2, RUNTIMES),
    ("spawn-local-1", "local", "spawn-1", 1, RUNTIMES),
    ("spawn-local-1000", "local", "spawn-1000", 1, RUNTIMES),
    ("yield-1-task", "inside", "yield-1", 1, RUNTIMES),
    ("yield-64-tasks", "inside", "yield-64", 1, RUNTIMES),
    ("ping-pong-1-worker", "inside", "ping-pong", 1, RUNTIMES),
    ("ping-pong-2-workers", "inside", "ping-pong", 2, RUNTIMES),
    ("channel-1-to-1", "inside", "channel-1-1", 2, RUNTIMES),
    ("channel-8-to-1", "inside", "channel-8-1", 2, RUNTIMES),
    ("channel-8-to-8", "inside", "channel-8-8", 2, RUNTIMES),
]
# Name, connections, payload, load and server mode.
SOCKETS = {
    "echo": [(f"closed-{conns}-{payload}", conns, payload, "closed", "plain")
             for payload in (SMALL, LARGE) for conns in (64, 1000, 5000)]
    + [(f"paced-{conns}", conns, SMALL, "20000", "plain") for conns in (64, 1000, 5000)],
    "skew": [
        ("even-paced", 64, SMALL, "5000", "plain"),
        ("busy-worker", 64, SMALL, "5000", "busy"),
        ("blocked-worker", 64, SMALL, "5000", "block"),
        ("one-worker-closed", 1000, SMALL, "closed", "one"),
        ("one-worker-paced", 1000, SMALL, "20000", "one"),
    ],
}
# For a load that is kept together, see docs/task-core-balance.md. Not part of the baseline.
BALANCE = [
    ("jumping-load", 1000, SMALL, "5000-120000", "plain"),
    ("one-long-in-200", 64, SMALL, "20000", "spike200"),
    ("one-long-in-2000", 64, SMALL, "20000", "spike2000"),
    # Requests that arrive one by one, from the client of perf/multicore. Every other fixed rate
    # is one of bursts, because defaults_client sleeps in steps of 1 ms.
    ("single-5000", 1000, SMALL, "=5000", "plain"),
    ("single-20000", 1000, SMALL, "=20000", "plain"),
    ("single-5000-64", 64, SMALL, "=5000", "plain"),
    ("burst-5000", 1000, SMALL, "=burst-5000", "plain"),
    ("burst-5000-64", 64, SMALL, "=burst-5000", "plain"),
    ("busy-worker-paced", 64, SMALL, "=5000", "busy"),
    ("single-20000-64", 64, SMALL, "=20000", "plain"),
    ("rest-burst-64", 64, SMALL, "=rest-burst", "plain"),
]
TAILS = [(f"tail-{mode}", 64, SMALL, "=20000", mode) for mode in ("busy", "block", "one", "spike200")]
EVERY = [case for cases in SOCKETS.values() for case in cases] + BALANCE + TAILS
BLOCKED_HELP = {f"blocked-worker-{part}": f"rescue-{part}" for part in ("first", "series")}
HOLD_CELLS = {"blocked-worker-active": "rescue-active", "blocked-worker-rest": "rescue-rest",
              "lookout-rare": "rescue-rare"}
RESCUE_STARTS = 500
DEPTH = {"closed-166-64": 166, "closed-250-64": 250}
DEPTH_ONE = {"closed-83-64": 83, "closed-125-64": 125}
DEPTH_ARMS = ("ritsu", "tokio", CANDIDATE, f"{CANDIDATE}@h32")
# The repeat of the present core in the quota group, and the blocks of one sample of its help cells.
REPEAT, HELP_BLOCKS = "ritsu@again", 200
DEPTH_CONTROLS = ("ritsu", "tokio", REPEAT)
# The paired cells of the replacement on free runners: rounds, and hosts for each cell.
SCREEN_ROUNDS, STAGE1_HOSTS, STAGE2_HOSTS, TAIL_BUSY_HOSTS = 10, 10, 15, 25
SINGLE_CELLS = ('single-5000', 'single-5000-64')
SINGLE_VOTES, SINGLE_MAX_HOSTS = 9, 20
METRICS = {"ns": "ns per operation", "rss_bytes": "resident bytes per task",
           "per_second": "replies per second", "mean_us": "mean, us", "p50_us": "p50, us", "p90_us": "p90, us", "p99_us": "p99, us",
           "p999_us": "p99.9, us", "cpu_us": "server CPU per reply, us"}
# Added after the first run to explain its results. They get no verdict.
DIAGNOSTIC = {"near": "share of requests less than 25 us after the one before", "busy_cpus": "CPUs in use", "client_cpus": "CPUs that the client uses", "sleeps_per_second": "sleeps of a thread per second", "launch_p99_us": "launch p99, us"}
PLAN = f"""Two worker threads for every runtime on two CPUs, the client on two others. {len(HOSTS)}
hosts for each group. Every round visits all runtimes of a scenario before the
next round. The order rotates by one each round and starts elsewhere on each host.

- A host's value is the median of its rounds. The table shows the median of the hosts.
- Noisy: the quartiles of a host are more than {NOISY}% of its median apart. Marked with ~.
- Ritsu wins or loses against a runtime if the median of the ratios within a round is
  at least {CLEAR}% to one side and at least 4 of 5 rounds agree, on every host. Anything
  else is unclear. There is no single score.
"""


def plan():
    print("## Rules, fixed before the run\n\n" + PLAN)
    print("| Group | Scenario | Setup |\n| --- | --- | --- |")
    for name, place, test, workers, _ in MICRO:
        print(f"| micro | {name} | {test}, {place}, {workers} workers |")
    for kind in ("trivial", "timer"):
        print(f"| micro | memory-{kind} | a million waiting tasks |")
    for group, cases in SOCKETS.items():
        for name, conns, payload, load, mode in cases:
            rate = "closed loop" if load == "closed" else f"{load} requests/s"
            print(f"| {group} | {name} | {conns} connections, {payload} bytes, {rate}, {mode} |")


def pinned(cpus, *command):
    """The number that a program prints, and what the whole process used."""
    prefix = ["taskset", "-c", ",".join(map(str, cpus))] if cpus else []
    before, start = resource.getrusage(resource.RUSAGE_CHILDREN), time.monotonic()
    value = float(run(*prefix, *command, timeout=120))
    after, wall = resource.getrusage(resource.RUSAGE_CHILDREN), time.monotonic() - start
    used = after.ru_utime + after.ru_stime - before.ru_utime - before.ru_stime
    return value, used / wall, (after.ru_nvcsw - before.ru_nvcsw) / wall


def micro_sample(case, runtime, cpus):
    name, place, test, workers, _ = case
    if place == "memory":
        return {"rss_bytes": pinned(cpus[0], *program("bench", runtime), "memory", test)[0]}
    where = [] if runtime == "go" else [place]
    values = pinned(cpus[0], *program("bench", runtime), *where, test, workers, MICRO_WINDOW)
    return dict(zip(("ns", "busy_cpus", "sleeps_per_second"), values))


def cpu_time(pid):
    """Nanoseconds of all threads. The main threads of the servers only wait."""
    if not LINUX:
        return 0
    total = 0
    for task in Path(f"/proc/{pid}/task").iterdir():
        total += int((task / "schedstat").read_text().split()[0])
    return total


def processors():
    """Those of the server and those of the client."""
    cpus = defaults.cpu_sets()
    if WORKERS > len(cpus[0] or range(WORKERS)):
        every = sorted(cpus[0] + cpus[1])
        if ARM and WORKERS < len(every):
            # Whole cores. The client gets what is left, and client_cpus shows whether that is enough.
            return [every[:WORKERS], every[WORKERS:]]
        # Only an indication: the client and the server share all processors.
        return [every] * 2
    return cpus


def physical_cpus(cpus):
    paths = [Path(f"/sys/devices/system/cpu/cpu{cpu}/topology/thread_siblings_list") for cpu in cpus]
    return {path.read_text().strip() for path in paths if path.is_file()}


def whole_time(pid):
    """Nanoseconds of a process with the threads that have ended, in steps of 10 ms. None if it has ended itself."""
    if not LINUX:
        return None
    try:
        fields = Path(f"/proc/{pid}/stat").read_text().rpartition(")")[2].split()
    except FileNotFoundError:
        return None
    return (int(fields[11]) + int(fields[12])) * 1_000_000_000 // os.sysconf("SC_CLK_TCK")


def on_this_machine(script):
    """A script for bpftrace. There is no epoll_wait on arm64, and naming it stops the whole script."""
    return script.replace("tracepoint:syscalls:sys_exit_epoll_wait, ", "") if ARM else script


def load_client(cpus, address, conns, payload, load, window, trace=None):
    """The client of a scenario. A rate after = means single arrivals at exact times."""
    if load in CAPACITY:
        from multicore.measure import LONG_WARM
        return defaults.Child(cpus, RELEASE / "multicore_client", address, conns, payload, load, LONG_WARM, window, 2)
    if load.startswith("="):
        # It spins, so it gets one thread, on CPUs that share nothing with the server.
        command = [RELEASE / "multicore_client"] if trace is None else [
            "env", f"QUOTA_TRACE_DIR={trace.path}", TRACE_BUILD / "release" / "multicore_client"]
        return defaults.Child(cpus, *command, address, conns, payload, load[1:], WARM, window, 1)
    command = [defaults.BIN / "defaults_client"] if trace is None else [
        "env", f"QUOTA_TRACE_DIR={trace.path}", TRACE_BUILD / "burst" / "release" / "defaults_client"]
    return defaults.Child(cpus, *command, f"tcp:{address}", conns, payload, load, WARM, window)


def socket_sample(case, runtime, cpus, quota=None, *, trace=None, settings=(), server_command=None):
    from swap_checks import quota_command, quota_stats, rates, snapshot

    _, conns, payload, load, mode = case
    # At 5,000 requests/s, p99.9 of 2 s would rest on ten requests.
    window = WINDOW if load == "closed" else PACED_WINDOW
    children = []
    own, workers = placed(runtime, cpus[0])
    try:
        counted = trace is not None and is_prototype(runtime)
        command = server_command or program("server", runtime, counters=counted, trace=trace is not None or bool(settings))
        if trace is not None:
            settings = (*settings, f"QUOTA_TRACE_DIR={trace.path}")
        if settings:
            command = ["env", *settings, *command]
        if quota is not None:
            command = quota_command(command, quota)
        server = defaults.Child(own, *command, workers, payload, mode)
        children.append(server)
        address, _ = server.expect("listening")
        client = load_client(cpus[1], address[0], conns, payload, load, window, trace)
        children.append(client)
        client.expect("connected")
        if trace is not None:
            trace.start(server.process.pid, int(address[0].rpartition(":")[2]))
            if counted:
                server.send("worker-counts")
                trace.counts("before", server.expect("counted")[1])
        server.send("noise")
        client.send("go")
        client.expect("begin")
        before, spent = cpu_time(server.process.pid), whole_time(client.process.pid)
        limited = case[0].startswith("quota-")
        if limited:
            first, start = snapshot(server.process.pid), time.monotonic()
        quota_before = quota_stats(quota, server.process.pid) if quota else {}
        client.expect("end")
        used = cpu_time(server.process.pid) - before
        quota_after = quota_stats(quota, server.process.pid) if quota else {}
        quota_load = rates(first, snapshot(server.process.pid), time.monotonic() - start) if limited else {}
        # Its threads end about now, so their own times cannot be read any more.
        ended = whole_time(client.process.pid)
        _, lines = client.expect("done")
        if trace is not None:
            trace.threads("after", server.process.pid)
            if counted:
                server.send("worker-counts")
                trace.counts("after", server.expect("counted")[1])
            server.send("quit")
            if server.process.wait(timeout=2):
                raise defaults.Failure("server did not flush the trace")
    finally:
        for child in children:
            child.close()
        if trace is not None:
            trace.finish()
    row = {} if spent is None or ended is None else {"client_cpus": (ended - spent) / 1e6 / window}
    row.update(quota_load)
    row.update({key: value - quota_before[key] for key, value in quota_after.items()})
    for line in lines:
        if line[0] == "replies":
            replies = int(line[1])
            row["replies"] = replies
            row["per_second"] = replies * 1000 / window
            row["cpu_us"] = used / 1000 / max(replies, 1)
        elif line[0] == "arrivals":
            row["sent"] = int(line[1])
            row["near"] = float(line[2])
        elif line[0] == "busy":
            row["client_busiest"] = max(map(float, line[1:]))
        elif line[0] == "average":
            row["mean_us"], row["p90_us"] = map(float, line[1:])
        elif line[0] == "lag":
            row["launch_p99_us"] = row["client_lag_us"] = float(line[3])
        elif line[0] == "latency" and len(line) == 6:
            # multicore_client has no per-owner rows.
            row["latency_samples"] = int(line[1])
            row |= dict(zip(("p50_us", "p99_us", "p999_us", "max_us"), map(float, line[2:]), strict=True))
        elif line[0] == "latency" and int(line[2]):
            # Only Ritsu can say which worker owns a connection.
            if line[1] != "all" and (runtime.partition("@")[0] != "ritsu" or mode == "plain"):
                continue
            prefix = "" if line[1] == "all" else line[1] + "_"
            row[prefix + "latency_samples"] = int(line[2])
            row |= {prefix + name: float(value) for name, value in zip(("p50_us", "p99_us", "p999_us", "max_us"), line[3:], strict=True)}
    if (not case[0].startswith(("quota-", "tail-")) and row.get("client_lag_us", 0) > 100):
        raise defaults.Failure(f"the client was late, {row['client_lag_us']} us at p99")
    if load == "=rest-burst" and not (79.2 <= row.get("per_second", 0) <= 80.8 and row.get("near", 0) >= .75):
        raise defaults.Failure("rest bursts did not deliver 80 replies/s with at least 75% close arrivals")
    return row


CAPACITY = ("capacity-private", "capacity-reuse")
CAPACITY_WINDOW = 10000
CAPACITY_ARMS = ("ritsu", "tokio", "proto-lazy", "proto-lazy@w2")


def capacity_sample(case, runtime, cpus):
    from multicore.measure import sample
    cell = dict(workers=2, conns=1000, load="closed", mode="plain", noisy=1,
                payload=LARGE, window=CAPACITY_WINDOW, client_load=case[0])
    return sample(cell, runtime, argparse.Namespace(place=lambda workers: cpus))


def depth_sample(scene, runtime, cpus, *, server_command=None):
    from multicore.measure import sample
    own, workers = placed(runtime, cpus[0])
    depths = DEPTH_ONE if workers == 1 else DEPTH if workers == 2 else {}
    if not LINUX or scene not in depths or not own or len(own) < workers or len(cpus[1]) != 2:
        raise defaults.Failure("queue depth needs the selected Linux server width and two client CPUs")
    cell = dict(workers=workers, conns=depths[scene], load="closed", mode="plain", noisy=1,
                payload=SMALL, window=PACED_WINDOW)
    row = sample(cell, runtime, argparse.Namespace(place=lambda _: (own[:workers], cpus[1])),
                 server_command=server_command)
    row["counts"] = int(row["counts"] and row["fewest_of_a_connection"] > 0
                        and 0 < row["client_busiest"] < .90 and row["busy_workers"] >= .9 * workers)
    return row


def capacity_report(root):
    """Only common rounds count. Never rank servers in a client qualification."""
    for scenario in CAPACITY:
        passed = True
        for host in HOSTS:
            path = root / f"baseline-capacity-{host}" / "capacity.csv"
            samples = {}
            if path.exists():
                with path.open(newline="") as file:
                    for row in csv.DictReader(file):
                        if row["scenario"] == scenario:
                            key = int(row["round"]), row["runtime"]
                            samples.setdefault(key, {})[row["metric"]] = float(row["value"])
            ratios = []
            for number in range(5):
                arms = [samples.get((number, name), {}) for name in CAPACITY_ARMS]
                if not all("counts" in arm and "per_second" in arm for arm in arms):
                    passed = False
                elif all(arm["counts"] == 1 and arm["per_second"] > 0 for arm in arms):
                    ratios.append(arms[3]["per_second"] / arms[2]["per_second"])
            ratio = statistics.median(ratios) if ratios else None
            passed &= len(ratios) >= 3 and 0.97 <= ratio <= 1.03
            print(f"{scenario}, host {host}: {len(ratios)}/5 common rounds, control ratio {ratio}\n")
        print(f"**{scenario}: {'qualified subject to checks' if passed else 'no verdict'}**\n")


def rescue_probe(scene, runtime, cpus, counters=False, *, command=None):
    own, workers = placed(runtime, cpus)
    if workers != 2:
        raise defaults.Failure("blocked-worker help requires two workers")
    prefix = ["taskset", "-c", ",".join(map(str, own))] if own else []
    command = command or program("probe", runtime, counters=counters)
    text = run(*prefix, *command, BLOCKED_HELP[scene], RESCUE_STARTS, timeout=120)
    p50, p99, p999, looks, calls = map(float, text.strip().split(","))
    if not 0 < p50 <= p99 <= p999 < math.inf:
        raise defaults.Failure(f"invalid rescue percentiles: {text.strip()}")
    if counters:
        looks, calls = looks / RESCUE_STARTS, calls / RESCUE_STARTS
        adaptive = is_adaptive(runtime)
        found, other = (calls, looks) if adaptive else (looks, calls)
        if not (0.98 <= found <= 1 and 0 <= other <= 0.02):
            raise defaults.Failure(f"{scene} {runtime}: patrol={looks:.1%}, call={calls:.1%}")
        return {"patrol_fraction": looks, "call_fraction": calls}
    return dict(p50_us=p50, p99_us=p99, p999_us=p999)


def hold_probe(scene, runtime, cpus, raw, counters=False):
    own, workers = placed(runtime, cpus)
    if workers != 2:
        raise defaults.Failure("lookout hold requires two workers")
    prefix = ["taskset", "-c", ",".join(map(str, own))] if own else []
    rare = scene == "lookout-rare"
    count = 20 if rare else RESCUE_STARTS
    def usage():
        return sum(resource.getrusage(resource.RUSAGE_CHILDREN)[:2])

    before = usage()
    text = run(*prefix, *program("probe", runtime, counters=counters), HOLD_CELLS[scene], count, timeout=150)
    cpu = usage() - before
    raw.write_text(text)
    return hold_rows(scene, text, count, cpu, counters)


def hold_rows(scene, text, count, cpu, counters):
    lines = list(csv.reader(text.splitlines()))
    rare = scene == "lookout-rare"
    labels = ("rare",) if rare else ("rest",) if scene == "blocked-worker-rest" else ("short", "long")
    row = {}
    for label in labels:
        stem = label + "_"
        marks = [parts[2:] for parts in lines if parts[:2] == ["counts", label]]
        if len(marks) != 1 or len(marks[0]) != 5:
            raise defaults.Failure(f"{label}: missing lookout counts")
        looks, finds, retries, rests, seconds = map(float, marks[0])
        if not 0 < seconds < math.inf:
            raise defaults.Failure(f"{label}: invalid sample duration")
        if counters:
            # No rest in an active cohort; a rest should precede every rest-separated attempt.
            if (label == "rest" and rests != count) or (label in ("short", "long") and rests):
                raise defaults.Failure(f"{label}: unexpected rest count {rests:g} for {count} attempts")
            row |= {stem + key: value for key, value in
                    zip(("looks_per_second", "finds", "retries", "rests"), (looks, finds, retries, rests))}
        if rare:
            attempts = [parts[1:] for parts in lines if parts[0] == "rare"]
            if len(attempts) != 1 or len(attempts[0]) != 2 or int(attempts[0][0]) != count:
                raise defaults.Failure("rare: missing attempts")
            missed = int(attempts[0][1])
            if missed or (counters and not 0.95 <= finds / seconds <= 1.05):
                raise defaults.Failure(f"rare: {finds:g} instrumented finds, {missed} misses in {seconds:.2f}s")
            if not counters:
                row |= {"cpu_us_per_second": cpu * 1e6 / seconds, "missed": missed}
            continue
        seeds = [parts[2:] for parts in lines if parts[:2] == ["seed", label]]
        if len(seeds) != 1 or len(seeds[0]) != 2 or seeds[0][1] != "0":
            raise defaults.Failure(f"{label}: seed did not get help")
        attempts = [parts[2:] for parts in lines if parts[:2] == ["attempt", label]]
        if len(attempts) != count or any(len(parts) != 4 or parts[3] not in ("0", "1") for parts in attempts):
            raise defaults.Failure(f"{label}: incomplete attempt data")
        if not counters:
            waits = sorted(int(parts[2]) for parts in attempts)
            row |= {stem + metric: waits[math.ceil(count * share) - 1] for metric, share in
                    (("p50_us", .5), ("p99_us", .99), ("p999_us", .999), ("max_us", 1))}
            row[stem + "missed"] = sum(int(parts[3]) for parts in attempts)
            row[stem + "seed_us"] = int(seeds[0][0])
    return row


def measure(options):
    group = options.group
    trace_quota = group == "quota-trace"
    build()
    build_prototypes(options.runtimes)
    if trace_quota:
        run("cargo", f"+{RUST}", "build", "--locked", "--release", "--bin", "server", "--bin", "multicore_client",
            "--features", "quota-trace", "--target-dir", TRACE_BUILD, cwd=HOME)
        build_prototypes(options.runtimes, counters=True, trace=True)
    if group in ('any', 'micro', 'swap', 'quota'):
        from replacement_atomic import record
        needs_probe = group in ('swap', 'quota') or (group == 'any' and any(
            re.fullmatch(options.only, scene) for scene in BLOCKED_HELP | HOLD_CELLS))
        kinds = ('bench',) if group == 'micro' else ('server', 'probe') if needs_probe else ('server',)
        record(options.out, RUST, {f'{kind}/{arm}': program(kind, arm)[-2]
                                  for kind in kinds for arm in options.runtimes if arm.partition('@')[0] != 'go'})
    if group == "micro":
        cases = MICRO + [(f"memory-{kind}", "memory", kind, WORKERS, RUNTIMES) for kind in ("trivial", "timer")]
        take = micro_sample
    elif group == "swap":
        import swap_checks
        cases = [(case,) for case in swap_checks.CASES]

        def take(case, runtime, cpus):
            return swap_checks.sample(case[0], cpus, program("probe", runtime), program("server", runtime),
                                      WORKERS, options.window, False)
    elif group == "quota":
        path = Path(os.environ["BASELINE_SERVER_CGROUP"])
        if WORKERS != 2 or (path / "cpu.max").read_text().split() != ["50000", "100000"]:
            raise SystemExit("quota requires two workers and a cgroup with cpu.max = 50000 100000")
        cases = [(name, 64, SMALL, "=20000", "busy") for name in ("quota-one-cpu", "quota-half-cpu", "quota-two-cpus")]
        cases += [("help-one-cpu",), ("help-half-cpu",), ("help-one-cpu-bare",)]

        def take(case, runtime, cpus):
            if case[0].startswith("help-"):
                import swap_checks
                number = len(list(options.out.glob(f"{case[0]}-{runtime}-*.log")))
                return swap_checks.help_sample(
                    program("probe", runtime), program("probe", runtime + "@0") if is_prototype(runtime) else None,
                    cpus[0][:1], WORKERS, HELP_BLOCKS * options.window // 10000,
                    options.out / f"{case[0]}-{runtime}-{number}.log", path if case[0] == "help-half-cpu" else None,
                    "help-bare" if case[0].endswith("-bare") else "help")
            if case[0] == "quota-two-cpus":
                # Four workers on both server CPUs, which are siblings of one core on x64.
                return socket_sample(case, f"{runtime}{':' if '@' in runtime else '@'}w4", cpus)
            return socket_sample(case, runtime, (cpus[0][:1], cpus[1]), path if case[0] == "quota-half-cpu" else None)
    elif trace_quota:
        cases = [("quota-trace-one-cpu", 64, SMALL, "=20000", "busy")]
    elif group == "capacity":
        if options.runtimes != CAPACITY_ARMS or WORKERS != 2 or options.rounds != 5 or not LINUX:
            raise SystemExit("capacity needs Linux, two workers, five rounds and " + ",".join(CAPACITY_ARMS))
        cases = [(scenario,) for scenario in CAPACITY]
        take = capacity_sample
    else:
        run("cargo", f"+{RUST}", "build", "--locked", "--release", "--bin", "defaults_client", cwd=ROOT)
        # Scenarios of several groups on one host, chosen with --only.
        cases = EVERY if group == "any" else SOCKETS[group]
        take = socket_sample
    hold_arms = tuple(name for name in options.runtimes if is_adaptive(name))
    help_arms = tuple(name for name in options.runtimes
                      if is_adaptive(name) or name.partition("@")[0] in ("proto-lazy", YIELD, FEW))
    if group == "any" and any(name.partition("@")[0] != "proto-lazy" for name in help_arms):
        cases = cases + [(scene,) for scene in BLOCKED_HELP]
    if group == "any" and hold_arms:
        cases = cases + [(scene,) for scene in HOLD_CELLS]
    depths = DEPTH_ONE | DEPTH
    new_depth = group == "any" and options.runtimes in (DEPTH_ARMS, DEPTH_CONTROLS)
    if new_depth:
        if WORKERS != 1:
            raise SystemExit("replacement depth requires one server worker")
        cases = [(scene,) for scene in DEPTH_ONE]
    elif group == "any" and SHARDS in options.runtimes:
        cases = cases + [(scene,) for scene in DEPTH]
    cases = [case for case in cases if re.fullmatch(options.only, case[0])]
    rescue_cases = [case[0] for case in cases if case[0] in BLOCKED_HELP]
    hold_cases = [case[0] for case in cases if case[0] in HOLD_CELLS]
    if not cases and (new_depth or group in ("swap", "quota", "quota-trace")):
        raise SystemExit("no depth, swap or quota scenario selected")
    options.out.mkdir(parents=True, exist_ok=True)
    cpus = processors()
    if new_depth and LINUX:
        cpus = cpus[0][:WORKERS], cpus[1]
    if LINUX and all(cpus):
        server = cpus[0][:1] if group in ("quota", "quota-trace") else cpus[0]
        a, b = physical_cpus(server), physical_cpus(cpus[1])
        (options.out / "placement.json").write_text(json.dumps(dict(
            server=server, client=cpus[1], physical_disjoint=bool(a and b and a.isdisjoint(b)),
        )) + "\n")
    if group == "quota":
        from swap_checks import burst, quota_command
        for runtime in options.runtimes:
            row = burst(quota_command(program("server", runtime), path),
                        (cpus[0][:1], cpus[1]), WORKERS, True, quota=path)
            print(f"quota native smoke {runtime}: server membership, cpu.stat and {row['replies']} replies", flush=True)
    print(f"server CPUs {cpus[0]}, client CPUs {cpus[1]}", flush=True)
    start, failures = time.monotonic(), 0
    with open(options.out / f"{group}.csv", "w", newline="") as file:
        writer = csv.writer(file)
        writer.writerow(("scenario", "runtime", "round", "metric", "value"))
        for case in cases:
            scene = case[0]
            if scene in HOLD_CELLS:
                runtimes = hold_arms
            elif scene in BLOCKED_HELP:
                runtimes = help_arms
            elif scene in depths:
                runtimes = options.runtimes
            else:
                able = case[4] if group == "micro" else RUNTIMES
                runtimes = tuple(name for name in options.runtimes if name.partition("@")[0] in able or is_prototype(name))
            for number in range(options.rounds):
                turn = (number + options.host) % len(runtimes)
                for runtime in runtimes[turn:] + runtimes[:turn]:
                    try:
                        if scene in HOLD_CELLS:
                            raw = options.out / f"{scene}-{runtime}-{number}.log"
                            row = hold_probe(scene, runtime, cpus[0], raw)
                        elif scene in BLOCKED_HELP:
                            row = rescue_probe(scene, runtime, cpus[0])
                        elif scene in depths:
                            row = depth_sample(scene, runtime, cpus)
                        elif trace_quota:
                            from quota_trace import Trace, analyze
                            place = cpus[0][:1], cpus[1][:1]
                            control = socket_sample(case, runtime, place)
                            spare = (cpus[0][1:] + cpus[1][1:])
                            if not spare:
                                raise defaults.Failure("quota trace needs a separate off-server tracer CPU")
                            trace = Trace(options.out / f"trace-{runtime}-{number}", *place, spare[0])
                            (trace.path / "untraced.json").write_text(json.dumps(control) + "\n")
                            row = socket_sample(case, runtime, place, trace=trace)
                            (trace.path / "traced.json").write_text(json.dumps(row) + "\n")
                            row.update(analyze(trace.path, row["latency_samples"], cpus=place[0]))
                            row["untraced_p99_us"] = control["p99_us"]
                            row["trace_p99_ratio"] = row["p99_us"] / control["p99_us"]
                        else:
                            row = take(case, runtime, cpus)
                    except (defaults.Failure, subprocess.SubprocessError) as error:
                        failures += 1
                        print(f"FAILED {case[0]} {runtime} round {number}: {error}", flush=True)
                        continue
                    for metric, value in row.items():
                        writer.writerow((case[0], runtime, number, metric, value if group == "capacity" or scene in depths else f"{value:.6g}"))
                    file.flush()
            print(f"{scene}: done after {time.monotonic() - start:.0f} s", flush=True)
        if rescue_cases:
            # Never instrument the samples, and qualify attribution on each measurement host.
            build_prototypes(help_arms, counters=True)
            for scene in rescue_cases:
                for runtime in help_arms:
                    try:
                        row = rescue_probe(scene, runtime, cpus[0], counters=True)
                    except (defaults.Failure, subprocess.SubprocessError) as error:
                        failures += 1
                        print(f"FAILED attribution: {error}", flush=True)
                        continue
                    for metric, value in row.items():
                        writer.writerow((scene, runtime, 0, metric, value))
        if hold_cases:
            build_prototypes(hold_arms, counters=True)
            for scene in hold_cases:
                for runtime in hold_arms:
                    raw = options.out / f"{scene}-{runtime}-counters.log"
                    try:
                        row = hold_probe(scene, runtime, cpus[0], raw, counters=True)
                    except (defaults.Failure, subprocess.SubprocessError) as error:
                        failures += 1
                        print(f"FAILED {scene} {runtime} counters: {error}", flush=True)
                        continue
                    for metric, value in row.items():
                        writer.writerow((scene, runtime, 0, metric, value))
    return bool(failures)


def verdict(values, scene, metric, other, hosts):
    """Ritsu against another runtime, and the ratio for each host."""
    higher = metric == "per_second"
    ratios, sides = [], []
    for host in hosts:
        ours, theirs = (values.get((scene, metric, name, host), {}) for name in ("ritsu", other))
        pairs = [ours[n] / theirs[n] for n in sorted(ours.keys() & theirs.keys()) if theirs[n]]
        if not pairs:
            return None
        ratio = statistics.median(pairs)
        ratios.append(ratio)
        enough = max(4, 0.8 * len(pairs))
        up = ratio >= 1 + CLEAR / 100 and sum(p > 1 for p in pairs) >= enough
        down = ratio <= 1 - CLEAR / 100 and sum(p < 1 for p in pairs) >= enough
        sides.append("wins" if (up if higher else down) else "loses" if (down if higher else up) else "")
    return sides[0] if sides[0] and len(set(sides)) == 1 else "unclear", ratios


def prototype_counts(options):
    """Counts of the prototype beside those of Ritsu and Tokio. They have no limits yet."""
    build()
    names = [name for name in options.runtimes if is_prototype(name)]
    build_prototypes(names)
    build_prototypes(names, counters=True)
    rows = [row for row in allocations() if row[1] in ("ritsu", "tokio")]
    for name in names:
        for work in (["proto"], ["memory", "proto"]):
            command = [*program("counts", name)[:-1], *work]
            lines = run(*command, timeout=600).splitlines()
            rows += [(metric, name, float(value)) for metric, _, value in csv.reader(lines)]
    details = []
    if LINUX:
        found, details = system_calls(("ritsu", "tokio", *names))
        rows += found
        for work, metric, n in (("spawn", "spawn_on_worker", 20_000), ("beside", "ms_beside_a_busy_worker", 500),
                                ("idle", "ms_of_an_idle_runtime", 500)):
            for name in names:
                once, twice = traced(name, work, n), traced(name, work, 2 * n)
                calls = sum(twice.values()) - sum(once.values())
                rows.append((f"system_calls/{metric}", name, calls / n))
    for name in names:
        if is_adaptive(name):
            # The split cases qualify attribution on the same host as the samples.
            continue
        # A round can wait until the next patrol, so a rare patrol gets fewer rounds.
        look = next((int(part) for part in name.partition("@")[2].split(":") if part.isdigit()), 1000)
        rounds = min(2000, max(100, 200_000_000 // look))
        found = run(*program("probe", name, counters=True), "rescue", rounds, timeout=300).strip().split(",")
        waits, (looked, called) = found[:3], map(int, found[3:])
        rows += [("rescue/rounds with a patrol, %", name, 100 * looked / rounds),
                 ("rescue/rounds with a call, %", name, 100 * called / rounds)]
        # A patrol can start just before the snapshot, or a call can be for other work.
        if looked < 0.98 * rounds or called > 0.02 * rounds:
            raise SystemExit(f"{name}: of {rounds} single tasks behind a blocked one, {looked} saw a patrol "
                             f"and {called} saw a call. Expected at least 98% and at most 2% respectively.")
        rows += [(f"rescue/{part}/us", name, float(value)) for part, value in zip(("p50", "p99", "p99.9"), waits)]
    for name in names:
        waits = run(*program("probe", name), "gap", 1000, timeout=300).strip().split(",")
        rows += [(f"socket_after_the_waiter_left/{part}/us", name, float(value))
                 for part, value in zip(("one/p50", "one/p99", "eight/p50", "eight/p99"), waits)]
    table = {}
    for metric, runtime, value in rows:
        table.setdefault(metric, {})[runtime] = value
    columns = ("ritsu", "tokio", *names)
    print("\n| Count | " + " | ".join(columns) + " |\n| --- |" + " ---: |" * len(columns))
    for metric, values in table.items():
        if any(name in values for name in names):
            print(f"| {metric} | " + " | ".join(show(values.get(name)) for name in columns) + " |")
    print("\n| System calls per operation | Runtime | Three rounds | Medians |\n| --- | --- | --- | --- |")
    for line in details:
        print("| " + " | ".join(line) + " |")


    options.out.mkdir(parents=True, exist_ok=True)
    with (options.out / "prototype-counts.csv").open("w", newline="") as file:
        writer = csv.writer(file)
        writer.writerow(("metric", "runtime", "value"))
        writer.writerows(rows)


# Waits for events, how many each returned, and how long a request lay in its socket until
# the server read it, in steps of 20 us.
TRACE = """
tracepoint:syscalls:sys_exit_epoll_wait, tracepoint:syscalls:sys_exit_epoll_pwait,
tracepoint:syscalls:sys_exit_epoll_pwait2 /pid == %d && args.ret >= 0/ {
  @waits = count(); @events = sum(args.ret); @size = hist(args.ret); @most = max(args.ret);
}
kprobe:sock_def_readable /!@since[arg0]/ { @since[arg0] = nsecs; }
kprobe:tcp_recvmsg /@since[arg0]/ {
  if (pid == %d) { @unread = lhist((nsecs - @since[arg0]) / 1000, 0, 20000, 20); }
  delete(@since[arg0]);
}
interval:ms:%d { exit(); }
END { clear(@since); }
"""


def unread(text, share):
    """The time below which this share of the requests lay in their sockets, in us."""
    steps = re.findall(r"^[\[(](\d+|\.\.\.), (\d+|\.\.\.)\)\s+(\d+) ", text.partition("@unread:")[2], re.M)
    left = share * sum(int(count) for _, _, count in steps)
    for _, end, count in steps:
        left -= int(count)
        if left <= 0:
            return end
    return "none"


def dissect(options):
    """Latency beside events per wait and the spread of replies over the connections."""
    build()
    build_prototypes(options.runtimes)
    run("cargo", f"+{RUST}", "build", "--locked", "--release", "--bin", "defaults_client", cwd=ROOT)
    cpus = defaults.cpu_sets()
    print("| Scenario | Runtime | Round | Replies/s | p50 | p99 | p99.9 | max | Fewest and most replies of a connection "
          "| Waits/s | Events per wait | Most | Unread p50 | Unread p99 |\n|" + " --- |" * 2 + " ---: |" * 12)
    for case in [case for case in EVERY if re.fullmatch(options.only, case[0])]:
        name, conns, payload, load, mode = case
        for number in range(options.rounds):
            turn = number % len(options.runtimes)
            for runtime in options.runtimes[turn:] + options.runtimes[:turn]:
                children = []
                try:
                    children.append(defaults.Child(cpus[0], *program("server", runtime), WORKERS, payload, mode))
                    address, _ = children[0].expect("listening")
                    client = load_client(cpus[1], address[0], conns, payload, load, WINDOW)
                    children.append(client)
                    client.expect("connected")
                    children[0].send("noise")
                    # The pid of taskset and env is that of the server.
                    trace = subprocess.Popen(["sudo", "bpftrace", "-e", on_this_machine(TRACE) % (*[children[0].process.pid] * 2, WINDOW)],
                                             stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
                    time.sleep(1.5)
                    client.send("go")
                    _, lines = client.expect("done")
                    text = trace.communicate(timeout=30)[0]
                finally:
                    for child in children:
                        child.close()
                found = {key: re.search(rf"@{key}: (\d+)", text) for key in ("waits", "events", "most")}
                waits, events, most = (int(match[1]) if match else 0 for match in found.values())
                replies = next(line for line in lines if line[0] == "replies")
                times = next(line for line in lines if line[:2] == ["latency", "all"])[3:]
                print(f"| {name} | {runtime} | {number} | {int(replies[1]) * 1000 // WINDOW:,} | "
                      + " | ".join(f"{float(part):,.0f}" for part in times)
                      + f" | {replies[2]} to {replies[3]} | {waits * 1000 // WINDOW:,} | {events / max(waits, 1):.1f} | {most} "
                      f"| {unread(text, .5)} | {unread(text, .99)} |",
                      flush=True)
                if number == 0:
                    print("\n".join("<!-- " + line + " -->" for line in text.partition("@unread:")[0].splitlines()
                                    if "[" in line), file=sys.stderr)


SCALE = (4, 8, 16, 64)


def prototype_scaling(options):
    """How the counts of one operation grow with the number of workers. No times."""
    global WORKERS
    before = WORKERS
    names = [name for name in options.runtimes if is_prototype(name)]
    print("\n| Work | Runtime | Workers | Per operation |\n| --- | --- | ---: | --- |")
    for name in names:
        features = "counters" + (",lazy-role" if name.startswith("proto-lazy") else "")
        run("cargo", f"+{RUST}", "build", "--locked", "--release", "-p", "ritsu-core-proto", "--features", features,
            "--example", "scaling", cwd=ROOT.parent)
        for work, times in (("spawn", 20_000), ("spawn-everywhere", 64_000), ("message", 20_000), ("wake", 500)):
            for workers in SCALE:
                command = [ROOT.parent / "target/release/examples/scaling", workers, work]
                once, twice = ({key: int(value) for key, value in csv.reader(run(*command, n).splitlines())}
                               for n in (times, 2 * times))
                parts = {key: (twice[key] - once[key]) / times for key in once}
                if LINUX:
                    calls = []
                    for n in (times, 2 * times):
                        with tempfile.TemporaryDirectory() as directory:
                            run("strace", "-f", "-qq", "-c", "-o", Path(directory) / "counts", *command, n)
                            found = strace_counts(Path(directory) / "counts")
                            # The pause of the thread that wakes is not a cost of the runtime.
                            calls.append(sum(count for call, (count, _) in found.items() if "nanosleep" not in call))
                    parts["system calls"] = (calls[1] - calls[0]) / times
                print(f"| {work} | {name} | {workers} | " + ", ".join(f"{key} {value:.3f}" for key, value in parts.items())
                      + " |", flush=True)
    for WORKERS in SCALE:
        print(f"\n{WORKERS} workers on two processors")
        prototype_work(options)
    WORKERS = before


def instructions(options):
    """Instructions of one operation by function, from callgrind. Calls of the kernel are not seen."""
    names = [case for case in MICRO if re.fullmatch(options.only, case[0])]
    flags = {"CARGO_PROFILE_RELEASE_DEBUG": "line-tables-only"}
    os.environ.update(flags)
    build()
    build_prototypes(options.runtimes)
    for name, place, test, workers, able in names:
        for runtime in options.runtimes:
            if runtime == "go" or runtime not in able and not is_prototype(runtime):
                continue
            found = []
            for count in (2000, 4000):
                with tempfile.TemporaryDirectory() as directory:
                    out = Path(directory) / "out"
                    run("valgrind", "--tool=callgrind", f"--callgrind-out-file={out}", *program("bench", runtime),
                        place, test, workers, 1, env=os.environ | {"BENCH_COUNT": str(count)}, stderr=subprocess.DEVNULL)
                    text = run("callgrind_annotate", "--threshold=100", "--show-percs=no", out)
                rows = re.findall(r"^\s*([\d,]+)\s+\S*?:(.+?)(?: \[[^\]]*\])?$", text, re.M)
                found.append(Counter())
                for value, function in rows:
                    found[-1][function] += int(value.replace(",", ""))
            each = {function: (found[1][function] - found[0][function]) / 2000 for function in found[1]}
            print(f"\n**{name}, {runtime}: {sum(each.values()):.0f} instructions**\n\n| Instructions | Function |\n| ---: | --- |")
            for function, value in sorted(each.items(), key=lambda part: -part[1])[:30]:
                if value >= 2:
                    print(f"| {value:.1f} | `{function[:150]}` |")


# Where a function belongs. The first pattern that fits counts, on the name of the function.
KINDS = [
    ("sleep, wake and switch", r"schedul|futex|wake|__switch|context_switch|finish_task|dequeue_|enqueue_|pick_next|update_curr|"
                               r"psi_|ttwu|try_to|resched|idle|hrtimer|select_task|cpuacct|rq_|_rq|update_load|update_cfs"),
    ("events", r"^(do_)?(sys_)?e?p(oll)?_|epoll|eventpoll|ep_"),
    ("network", r"tcp|skb|inet|ip_|sock|sk_|net|loopback|dev_|nf_|napi|qdisc|xmit|softirq|csum|copy_|_copy|import_|iov"),
    ("entry and exit of a call", r"syscall|entry_|exit_to|do_syscall|fpregs|x64_sys|ret_from|audit"),
]


def diagnostic_cases(only, cases):
    for case in cases:
        if re.fullmatch(only, case[0]):
            yield (*case, WINDOW)
    for name in CAPACITY:
        if re.fullmatch(only, name):
            yield name, 1000, LARGE, name, "plain", CAPACITY_WINDOW


def profile(options):
    """CPU time of a server by function, in us for each reply. Sampled, so only for attribution."""
    build()
    build_prototypes(options.runtimes)
    run("cargo", f"+{RUST}", "build", "--locked", "--release", "--bin", "defaults_client", cwd=ROOT)
    cpus = defaults.cpu_sets()
    print("server CPUs", cpus[0], "client CPUs", cpus[1])
    for name, conns, payload, load, mode, window in diagnostic_cases(options.only, EVERY):
        for runtime in options.runtimes:
            samples, used, count, stats = Counter(), 0, 0, Counter()
            own, workers = placed(runtime, cpus[0])
            for number in range(options.rounds):
                children = []
                try:
                    server = defaults.Child(own, *program("server", runtime), workers, payload, mode)
                    children.append(server)
                    address, _ = server.expect("listening")
                    client = load_client(cpus[1], address[0], conns, payload, load, window)
                    children.append(client)
                    client.expect("connected")
                    server.send("noise")
                    client.send("go")
                    client.expect("begin")
                    pid, before = server.process.pid, cpu_time(server.process.pid)
                    with tempfile.TemporaryDirectory() as directory:
                        file = Path(directory) / "perf"
                        if number % 2 == 0:
                            tool = ["record", "-q", "-e", "cpu-clock", "-F", "4999", "-o", file]
                        else:
                            tool = ["stat", "-x", ",", "-o", file, "-e",
                                    "task-clock,context-switches,cpu-migrations,cycles,instructions,cache-misses"]
                        subprocess.run(["sudo", "perf", *map(str, tool), "-p", str(pid), "--", "sleep", "1.5"],
                                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                        client.expect("end")
                        spent = cpu_time(pid) - before
                        _, lines = client.expect("done")
                        replies = next(int(line[1]) for line in lines if line[0] == "replies")
                        if number % 2 == 0:
                            used, count = used + spent, count + replies
                            text = run("sudo", "perf", "script", "-i", file, "-F", "ip,sym", stderr=subprocess.DEVNULL)
                            samples.update(line.split(None, 1)[1].partition("+")[0].strip() for line in text.splitlines()
                                           if len(line.split(None, 1)) == 2)
                        else:
                            for line in run("sudo", "cat", file).splitlines():
                                part = line.split(",")
                                if len(part) > 2 and re.fullmatch(r"[\d.]+", part[0]):
                                    # 1.5 s out of the window.
                                    stats[part[2]] += float(part[0]) / (replies * 1500 / window)
                finally:
                    for child in children:
                        child.close()
            each = used / 1000 / max(count, 1)
            whole = max(sum(samples.values()), 1)
            kinds = Counter()
            for symbol, value in samples.items():
                user = "::" in symbol or symbol.startswith(("<", "_R", "[unknown"))
                kind = "user code" if user else next((k for k, pattern in KINDS if re.search(pattern, symbol)), "other kernel and libc")
                kinds[kind] += value
            print(f"\n**{name}, {runtime}: {each:.2f} us for each reply, {whole} samples**\n\n| Kind | us |\n| --- | ---: |")
            for kind, value in kinds.most_common():
                print(f"| {kind} | {each * value / whole:.2f} |")
            print("\n| Counter | For each reply |\n| --- | ---: |")
            for event, value in stats.items():
                print(f"| {event} | {value / max(options.rounds // 2, 1):.3f} |")
            print("\n| Function | us |\n| --- | ---: |")
            for symbol, value in samples.most_common(45):
                print(f"| `{symbol[:110]}` | {each * value / whole:.3f} |", flush=True)


# What each thread of a server did, the same for every runtime. The tracing costs time, so
# the CPU times of such a run are only good to compare the threads.
THREADS = """
tracepoint:raw_syscalls:sys_enter /pid == %d/ { @calls[tid, args.id] = count(); }
tracepoint:sched:sched_switch /pid == %d && args.prev_state != 0/ { @sleeps[tid] = count(); }
tracepoint:syscalls:sys_exit_epoll_wait, tracepoint:syscalls:sys_exit_epoll_pwait,
tracepoint:syscalls:sys_exit_epoll_pwait2 /pid == %d/ {
  if (args.ret > 0) { @full[tid] = count(); @events[tid] = sum(args.ret); } else { @empty[tid] = count(); }
}
interval:ms:%d { exit(); }
"""
ARM = platform.machine() in ("aarch64", "arm64")
CALLS = {22: "epoll_pwait", 63: "read", 64: "write", 86: "timerfd_settime", 98: "futex", 115: "clock_nanosleep",
         206: "sendto", 207: "recvfrom", 441: "epoll_pwait2"} if ARM else {
         0: "read", 1: "write", 35: "nanosleep", 44: "sendto", 45: "recvfrom", 202: "futex", 230: "clock_nanosleep",
         232: "epoll_wait", 281: "epoll_pwait", 286: "timerfd_settime", 441: "epoll_pwait2"}
LONE = [("lone", 1, SMALL, "closed", "plain")]


def ran(pid):
    """Nanoseconds on a CPU of each thread."""
    return {int(path.parent.name): int(path.read_text().split()[0]) for path in Path(f"/proc/{pid}/task").glob("*/schedstat")}


def threads(options):
    """Sleeps, waits, events and system calls of each thread for each reply."""
    build()
    build_prototypes(options.runtimes)
    run("cargo", f"+{RUST}", "build", "--locked", "--release", "--bin", "defaults_client", cwd=ROOT)
    cpus = defaults.cpu_sets()
    print("| Scenario | Runtime | Round | Thread | CPU us | Sleeps | Waits with events | Events of such a wait | Empty waits | Calls |\n|"
          + " --- |" * 2 + " ---: |" * 7 + " --- |")
    for name, conns, payload, load, mode, window in diagnostic_cases(options.only, EVERY + LONE):
        for number in range(options.rounds):
            turn = number % len(options.runtimes)
            for runtime in options.runtimes[turn:] + options.runtimes[:turn]:
                children = []
                try:
                    own, workers = placed(runtime, cpus[0])
                    server = defaults.Child(own, *program("server", runtime), workers, payload, mode)
                    children.append(server)
                    address, _ = server.expect("listening")
                    client = load_client(cpus[1], address[0], conns, payload, load, window)
                    children.append(client)
                    client.expect("connected")
                    server.send("noise")
                    pid = server.process.pid
                    client.send("go")
                    # The long capacity window leaves time to attach after warm-up.
                    if load in CAPACITY:
                        client.expect("begin")
                    script = on_this_machine(THREADS) % (pid, pid, pid, window // 4)
                    if load in CAPACITY:
                        script += f"""
tracepoint:syscalls:sys_exit_recvfrom /pid == {pid} && args.ret == -11/ {{ @recv_eagain[tid] = count(); }}
tracepoint:syscalls:sys_exit_sendto /pid == {pid} && args.ret == -11/ {{ @send_eagain[tid] = count(); }}
"""
                    trace = subprocess.Popen(["sudo", "bpftrace", "-e", script],
                                             stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
                    if load not in CAPACITY:
                        client.expect("begin")
                    before = ran(pid)
                    client.expect("end")
                    after = ran(pid)
                    _, lines = client.expect("done")
                    text = trace.communicate(timeout=30)[0]
                finally:
                    for child in children:
                        child.close()
                replies = next(int(line[1]) for line in lines if line[0] == "replies")
                counted = replies / 4
                found = {key: {int(tid): int(value) for tid, value in re.findall(rf"@{key}\[(\d+)\]: (\d+)", text)}
                         for key in ("sleeps", "full", "events", "empty")}
                calls = {}
                for tid, call, value in re.findall(r"@calls\[(\d+), (\d+)\]: (\d+)", text):
                    calls.setdefault(int(tid), {})[CALLS.get(int(call), call)] = int(value) / counted
                if load in CAPACITY and (trace.returncode or not calls):
                    raise RuntimeError(f"missing capacity counts: {text}")
                for key, tid, value in re.findall(r"@(recv_eagain|send_eagain)\[(\d+)\]: (\d+)", text):
                    calls.setdefault(int(tid), {})[key] = int(value) / counted
                order = sorted(after, key=lambda tid: before.get(tid, 0) - after[tid])
                for place, tid in enumerate(order, 1):
                    if tid not in calls:
                        continue
                    sleeps, full, events, empty = (found[key].get(tid, 0) for key in ("sleeps", "full", "events", "empty"))
                    listed = ", ".join(f"{call} {value:.3f}" for call, value in sorted(calls[tid].items(), key=lambda part: -part[1])
                                       if value >= 0.001)
                    print(f"| {name} | {runtime} | {number} | {place} | {(after[tid] - before.get(tid, 0)) / 1000 / replies:.2f} "
                          f"| {sleeps / counted:.3f} | {full / counted:.3f} | {events / max(full, 1):.2f} | {empty / counted:.3f} | {listed} |", flush=True)


def prototype_work(options):
    """What a worker did for each reply: moves, calls, handovers, sleeps and looks."""
    run("cargo", f"+{RUST}", "build", "--locked", "--release", "--bin", "defaults_client", cwd=ROOT)
    run("cargo", f"+{RUST}", "build", "--locked", "--release", "--bin", "multicore_client", cwd=HOME)
    names = [name for name in options.runtimes if is_prototype(name)]
    build_prototypes(names, counters=True)
    cpus = processors()
    print("\n| Scenario | Runtime | Replies | Per reply |\n| --- | --- | ---: | --- |")
    for case in [case for case in EVERY if re.fullmatch(options.only, case[0])]:
        name, conns, payload, load, mode = case
        for runtime in names:
            server = defaults.Child(cpus[0], *program("server", runtime, counters=True), WORKERS, payload, mode)
            client = None
            try:
                address, _ = server.expect("listening")
                client = load_client(cpus[1], address[0], conns, payload, load, WINDOW)
                client.expect("connected")
                server.send("noise")
                trace = LINUX and shutil.which("bpftrace") and subprocess.Popen(
                    ["sudo", "bpftrace", "-B", "line", "-e",
                     # The counter with its time, on the clock of time.monotonic_ns.
                     "tracepoint:raw_syscalls:sys_enter /pid == %d/ { @calls = count(); } "
                     "interval:ms:20 { printf(\"at %%llu\\n\", nsecs); print(@calls); } "
                     "interval:ms:%d { exit(); }" % (server.process.pid, WARM + 3 * WINDOW + 3000)],
                    stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
                # The first start of bpftrace takes seconds. The first sample tells that it counts.
                while trace and not trace.stdout.readline().startswith("at "):
                    if trace.poll() is not None:
                        raise SystemExit("bpftrace ended before it counted")
                client.send("go")
                seen, times = [], []
                for word in ("begin", "end"):
                    client.expect(word)
                    times.append(time.monotonic_ns())
                    server.send("counts")
                    seen.append({line[1]: int(line[2]) for line in server.expect("counted")[1] if line[0] == "count"})
                _, lines = client.expect("done")
            finally:
                for child in (server, client):
                    if child:
                        child.close()
            replies = next(int(line[1]) for line in lines if line[0] == "replies")
            text = ", ".join(f"{what} {(seen[1][what] - seen[0][what]) / replies:.4f}" for what in seen[0])
            if trace:
                printed = trace.communicate(timeout=60)[0]
                points = [tuple(map(int, point)) for point in
                          re.findall(r"^at (\d+)\s+@calls: (\d+)$", printed, re.M)]

                def calls_at(moment):
                    """The counter at this time, on the line between the two samples around it."""
                    after = next(place for place, point in enumerate(points) if point[0] >= moment)
                    (from_time, low), (to_time, high) = points[after - 1], points[after]
                    return low + (high - low) * (moment - from_time) / (to_time - from_time)

                if len(points) < 2 or not points[0][0] < times[0] < times[1] < points[-1][0]:
                    raise SystemExit(f"bpftrace did not cover the window: {len(points)} samples, {times}\n{printed[:1500]}")
                calls = (calls_at(times[1]) - calls_at(times[0])) / replies
                # In a closed loop each reply takes a read and a write of its own. The rest is for the
                # requests that are under way at the ends of the window.
                if load == "closed" and calls < 1.9:
                    raise SystemExit(f"{calls:.4f} system calls for each reply cannot be, it takes two: the windows differ")
                text += f", system calls {calls:.4f}"
            print(f"| {name} | {runtime} | {replies:,} | {text} |", flush=True)


def compare(options):
    """Each prototype against Ritsu and Tokio: the median of the ratios within a round, for each host."""
    values, order, hosts = {}, {}, {}
    capacity = any(options.root.glob("baseline-capacity-*"))
    if capacity:
        capacity_report(options.root)
    for path in sorted(options.root.glob("baseline-*/*.csv")):
        host = path.parent.name
        if host.startswith("baseline-capacity-"):
            continue
        with open(path, newline="") as file:
            for row in csv.DictReader(file):
                key = row["scenario"], row["metric"]
                order.setdefault(key, None)
                hosts.setdefault(key, {})[host] = None
                values.setdefault((*key, row["runtime"], host), {})[int(row["round"])] = float(row["value"])
    if capacity and not order:
        return
    names = [name for name in options.runtimes if is_prototype(name)]
    known = [name for name in options.runtimes if not is_prototype(name)]
    prior_shards = tuple(name for name in names if name.startswith(SHARDS + "+"))
    print("Medians of the hosts. In brackets, paired ratios to references and controls, lowest to highest host.\n")
    print("| Scenario | Metric | " + " | ".join(known + names) + " |\n| --- | --- |" + " ---: |" * len(known + names))
    for key in order:
        cells = []
        for name in known + names:
            medians = [statistics.median(rounds.values()) for host in hosts[key]
                       if (rounds := values.get((*key, name, host)))]
            text = show(statistics.median(medians)) if medians else ""
            others = ("ritsu", "tokio") if is_prototype(name) else ()
            arm, sep, placement = name.partition("@")
            if arm in (FEW, FEW_SHARDS):
                control = SHARDS if arm == FEW_SHARDS else "proto-lazy"
                others = tuple(ref + sep + placement for ref in ("ritsu", "tokio", control))
            elif name == ADAPTIVE:
                others += ("proto-lazy",)
            elif name == SHARDS:
                others += (ADAPTIVE, *prior_shards)
            elif name in CANDIDATES and f"{name}+{CONFIRMATION_BASE}" in names:
                others += (CONFIRMATION_FIXED, f"{name}+{CONFIRMATION_BASE}")
            elif is_adaptive(name):
                others += (ADAPTIVE,)
            for other in others:
                ratios = []
                for host in hosts[key]:
                    ours, theirs = (values.get((*key, one, host), {}) for one in (name, other))
                    pairs = [ours[n] / theirs[n] for n in ours.keys() & theirs.keys() if theirs[n]]
                    ratios += [statistics.median(pairs)] if pairs else []
                label = ({"proto-lazy": "control", ADAPTIVE: "hold 8"}.get(other, other[0])
                         if other not in prior_shards else other.partition("+")[2])
                if arm in (FEW, FEW_SHARDS) and other.startswith("proto-"):
                    label = "control"
                if other.endswith("+" + CONFIRMATION_BASE):
                    label = "pre-confirmation"
                text += f" ({label} {min(ratios):.2f}-{max(ratios):.2f})" if ratios else ""
            cells.append(text)
        print(f"| {key[0]} | {(METRICS | DIAGNOSTIC).get(key[1], key[1])} | " + " | ".join(cells) + " |")


def report(options):
    values, order = {}, {}
    hosts = {}
    for group in ("micro", *SOCKETS):
        for path in sorted(options.root.glob(f"baseline-{group}-*/{group}.csv")):
            host = path.parent.name.rsplit("-", 1)[1]
            hosts.setdefault(group, []).append(host)
            with open(path, newline="") as file:
                for row in csv.DictReader(file):
                    key = row["scenario"], row["metric"]
                    order.setdefault(key, group)
                    values.setdefault((*key, row["runtime"], host), {})[int(row["round"])] = float(row["value"])
        if len(hosts.get(group, [])) != len(HOSTS):
            print(f"**{group}: {len(hosts.get(group, []))} of {len(HOSTS)} hosts have results.**\n")
    summary, tally = [], {}
    print("| Scenario | Metric | " + " | ".join(RUNTIMES)
          + " | Ritsu against tokio | smol | go |\n| --- | --- |" + " ---: |" * 4 + " --- |" * 3)
    for (scene, metric), group in order.items():
        cells, verdicts = {}, []
        for runtime in RUNTIMES:
            medians, noisy = [], False
            for host in hosts[group]:
                rounds = values.get((scene, metric, runtime, host))
                if not rounds:
                    continue
                spread = defaults.spread(rounds.values())
                loud = spread["q3"] - spread["q1"] > NOISY / 100 * abs(spread["median"])
                noisy |= loud
                medians.append(spread["median"])
                summary.append(dict(scenario=scene, metric=metric, runtime=runtime, host=host,
                                    rounds=spread["rounds"], noisy=int(loud),
                                    **{k: f"{spread[k]:.6g}" for k in ("median", "q1", "q3", "min", "max")}))
            if medians:
                cells[runtime] = show(statistics.median(medians)) + ("~" if noisy else "")
        for other in RUNTIMES[1:]:
            found = verdict(values, scene, metric, other, hosts[group])
            if found is None or metric in DIAGNOSTIC:
                verdicts.append("")
                continue
            word, ratios = found
            tally.setdefault(other, {}).setdefault(word, []).append(f"{scene} {metric}")
            verdicts.append(f"{word}, {min(ratios):.2f} to {max(ratios):.2f}x")
        print(f"| {scene} | {(METRICS | DIAGNOSTIC).get(metric, metric)} | "
              + " | ".join([*(cells.get(name, "") for name in RUNTIMES), *verdicts]) + " |")
    print("\nRatios are Ritsu to the other runtime, lowest to highest host.")
    for other, words in tally.items():
        print(f"\n**Against {other}:** " + ", ".join(f"{word} {len(cells)}" for word, cells in sorted(words.items())))
    if options.csv:
        with open(options.csv, "w", newline="") as file:
            writer = csv.DictWriter(file, summary[0])
            writer.writeheader()
            writer.writerows(summary)
    return any(len(hosts.get(group, [])) != len(HOSTS) for group in ("micro", *SOCKETS))


def main():
    global WORKERS, PACED_WINDOW
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("group", choices=["counts", "micro", "overload", "capacity", "swap", "quota", "quota-trace", *SOCKETS, "plan", "report", "tighten",
                                          "prototype-counts", "prototype-work", "prototype-scaling", "threads", "instructions", "profile", "alarm", "any", "dissect", "compare", "h1cost", "busy-trace", "single-trace"])
    parser.add_argument("root", nargs="?", type=Path, help="artifacts to report, or counts.csv")
    parser.add_argument("--out", type=Path, default=Path("baseline-results"))
    parser.add_argument("--rounds", type=int, default=5)
    parser.add_argument("--host", type=int, default=0, help="number of this host, for the order")
    parser.add_argument("--window", type=int, default=PACED_WINDOW, help="ms of a load with a fixed rate")
    parser.add_argument("--workers", type=int, default=WORKERS, help="more than two only as an indication")
    parser.add_argument("--csv", type=Path, help="file for the summary of a report")
    parser.add_argument("--only", default=".*", help="regular expression for whole scenario names")
    parser.add_argument("--runtimes", type=lambda text: tuple(text.split(",")), default=RUNTIMES,
                        help="runtimes to measure, such as ritsu,tokio,proto-lazy")
    parser.add_argument("--smoke", type=Path, help="check swap or quota plumbing using binaries in DIR, without timing")
    options = parser.parse_args()
    if options.smoke:
        if options.group not in ("swap", "quota"):
            parser.error("--smoke requires swap or quota")
        import swap_checks
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory)
            if options.group == "quota":
                # Portable smoke uses regular files; Linux Actions checks the real cgroup before sampling.
                (path / "cpu.stat").write_text("nr_periods 0\nnr_throttled 0\nthrottled_usec 0\n")
            for runtime in ("ritsu", "tokio", "proto"):
                server = [options.smoke / "server", runtime]
                if options.group == "quota":
                    command = swap_checks.quota_command(server, path, native=False)
                    row = swap_checks.burst(command, (None, None), options.workers, True, quota=path)
                    print(f"quota fixture smoke {runtime}: server membership, cpu.stat and {row['replies']} replies (no kernel quota)")
                else:
                    for case in swap_checks.CASES:
                        row = swap_checks.sample(case, (None, None), [options.smoke / "probe", runtime],
                                                 server, options.workers, 0, True)
                        print(f"{runtime} {case}: {row}")
        return 0
    if options.group == "quota-trace" and (options.workers != 2 or options.window != 2000):
        parser.error("quota-trace uses two workers and a 2000 ms diagnostic window")
    if options.group in ("swap", "quota", "quota-trace"):
        if not LINUX or os.getenv("GITHUB_ACTIONS") != "true":
            parser.error("swap and quota timings require Linux Actions; use swap --smoke for a local check")
        if any(name not in ("ritsu", "tokio", REPEAT) and name not in PROTOTYPES for name in options.runtimes):
            parser.error("swap and quota require ritsu, tokio and/or a prototype without placement or watch overrides")
    unknown = {name for name in options.runtimes if name.partition("@")[0] not in RUNTIMES and not is_prototype(name)}
    if unknown:
        parser.error(f"unknown runtimes: {', '.join(sorted(unknown))}")
    WORKERS, PACED_WINDOW = options.workers, options.window
    if options.group == "h1cost":
        import h1cost
        return h1cost.main(options.rounds, options.only)
    if options.group == "overload":
        from multicore.overload import rehearse
        return rehearse(options, RUST)
    if options.group == "compare" and options.root and list(options.root.rglob('overload.jsonl')):
        from multicore.overload import compare_runs
        return compare_runs(options.root)
    if options.group == "prototype-scaling":
        return prototype_scaling(options)
    if options.group == "prototype-counts":
        return prototype_counts(options)
    if options.group == "alarm":
        for _ in range(options.rounds):
            print(run("cargo", f"+{RUST}", "run", "-q", "--locked", "--release", "-p", "ritsu-core-proto",
                      "--example", "alarm_cost", cwd=ROOT.parent), flush=True)
        return None
    if options.group == "profile":
        return profile(options)
    if options.group == "instructions":
        return instructions(options)
    if options.group == "threads":
        return threads(options)
    if options.group == "dissect":
        return dissect(options)
    if options.group == "prototype-work":
        return prototype_work(options)
    if options.group == "compare":
        return compare(options)
    if options.group == "plan":
        return plan()
    if options.group == "report":
        if options.root is None:
            parser.error("report needs a directory")
        return report(options)
    if options.group == "tighten":
        if options.root is None:
            parser.error("tighten needs a file")
        return tighten(options.root)
    if options.rounds < 1:
        parser.error("rounds must be positive")
    if options.group == "single-trace":
        import single_trace
        return single_trace.measure(sys.modules[__name__], options)
    if options.group == "busy-trace":
        import busy_worker
        return busy_worker.measure(sys.modules[__name__], options)
    return counts(options) if options.group == "counts" else measure(options)


if __name__ == "__main__":
    sys.exit(main())
