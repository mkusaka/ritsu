"""Ritsu, the new task core, Tokio and Go with 1 to 16 and more workers.

    python3 perf/multicore/measure.py plan
    python3 perf/multicore/measure.py probe
    python3 perf/multicore/measure.py run --out DIR [--minutes N] [--workers 1,2,4]
    python3 perf/multicore/measure.py report DIR...

Probe says in two minutes what a machine really offers. The workflow multicore.yml runs all of
this. By hand, start perf/multicore/setup.sh first on an idle Ubuntu machine. See
docs/multicore.md. The servers and the small tests are those of perf/baseline, the client is
perf/multicore/client.rs.
"""
import argparse
import csv
import gc
import json
import math
import os
from pathlib import Path
import multiprocessing
import re
import statistics
import subprocess
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import baseline  # noqa: E402
import defaults  # noqa: E402

LINUX = sys.platform.startswith("linux")
CLIENT = baseline.RELEASE / "multicore_client"

# ---- Fixed before the first run. Do not adjust it to a result. ----

CORE = "proto-lazy"
if os.getenv("RITSU_MULTICORE_CANDIDATE") == "true":
    layout = os.getenv("PROTO_CANDIDATE_LAYOUT", "shared")
    CORE = next(arm for arm, name in baseline.CANDIDATES.items() if name == layout)
RUNTIMES = ("ritsu", CORE, "tokio", "go")
PUBLIC = ("ritsu", "tokio", "candidate", "candidate, again")
# Only Ritsu can put every connection on one worker. For the others that load is the plain one.
ONE = "ritsu, all on worker 0"
# The new core a second time in the same round. It shows what a difference between two runtimes means.
AGAIN = f"{CORE}, again"
WORKERS = (1, 2, 4, 8, 12, 16)
ROUNDS, FEWEST = 5, 3
WINDOW, WARM, LONG_WARM, MICRO_WINDOW = 2000, 750, 1500, 200
PAYLOAD = 64
CLEAR, AGREE = 5, 0.8
# A sample without these does not count.
MOST_BUSY, MOST_LAG, MOST_STEAL, MOST_DRIFT = 0.9, 100, 0.01, 0.1
# Jobs of one architecture that have to agree. Medians of the jobs further apart than this are marked.
JOBS, SPREAD = 3, 10
# Loads that grow with the workers, as parts of what Tokio reached in a trial before the first round.
SHARES = {"tenth": 0.1, "half": 0.5}
# Requests/s of the load that jumps. The low one does not grow, because the cell asks how fast the other workers join.
LOW, HIGH = 5000, 60_000
# A smaller set that shows early whether a design scales at all. Every worker is busy in these cells, so
# it does not depend on the rules for workers that run dry.
EARLY = {
    "runtimes": ("ritsu", CORE, "tokio", AGAIN), "workers": (1, 8, 12, 16), "rounds": 10,
    "cells": ("closed, 1,000", "spawn and join, every worker", "ping-pong, a pair for each worker", "channel, 8 to 8"),
}
# The client may be too weak for 16 workers. Only this cell has 12 as well.
BETWEEN = 12
# Gains of the new core from more workers, as a part of the gains of Tokio.
AS_GOOD = 0.95
# From here on a lock counts as the limit: the part of the operations that found it held, or, for locks of the
# kernel, the part of the time of a worker that it waited.
HELD, WAITED = 0.05, 0.05
# Writes of the shared word of offers for each reply. Its author expects almost none while all are busy.
FEW_WRITES = 0.01
# The cells in which every worker is busy show the waits for locks.
TRACED = ("closed, 64 each", "closed, 1,000")
PLAN = f"""The servers run W worker threads on W physical cores of one NUMA node, one hardware thread of each. The
client has other whole cores, all their hardware threads. One more core is left to the system.

- **Order.** A round visits every cell once. Within a cell the runtimes run one after another, and their order moves
  on by one with each round. {ROUNDS} rounds. If the time is up, the set ends after a complete round. Fewer than
  {FEWEST} rounds give no verdict.
- **Sample.** A new server process, {WARM} ms of warm-up, {LONG_WARM} ms from 1,000 connections on, {WINDOW} ms measured. Small
  tests run {MICRO_WINDOW} ms after a warm-up of their own.
- **A sample counts only if** no thread of the client was busy for more than {MOST_BUSY:.0%} of the window in a closed loop, the
  client started 99% of paced requests less than {MOST_LAG} us late, other guests took less than {MOST_STEAL:.0%} of the time, and
  in a closed loop the halves of the window differ by less than {MOST_DRIFT:.0%}.
- **The machine is judged first.** Nothing is measured if a loop on all CPUs loses more than {MOST_STEAL:.0%} of the time on the median
  CPU or {5 * MOST_STEAL:.0%} on one, or if the threads of a core are not those that the kernel names. Another job takes its place.
- **Verdict.** A is better than B in a metric if the median of the ratios within a round is at least {CLEAR}% to its
  side and at least {AGREE:.0%} of the rounds agree. Otherwise the cell is open. A cell needs {FEWEST} rounds in which both
  samples count. The comparisons are the new core against Tokio, which is the goal, and against Ritsu.
- **Against itself.** The early set measures the new core twice in each round. If the median of that ratio is {CLEAR}% or more
  away from 1 in a job, the cell has no verdict there.
- **One job is one opinion,** because these are virtual machines with neighbours. A set is {JOBS} jobs on one architecture.
  The report starts with the spread of their medians and marks more than {SPREAD}%. A verdict stands only if all jobs
  of the architecture agree. Architectures are never mixed.
- A request costs the client nearly as much CPU as the server. With 16 workers on 30 cores the client has only 13, so
  its closed loops are probably rejected by the first rule. The paced loads and the small tests remain.
- p99.9 at 5,000 requests/s rests on 10 requests for each sample. It is shown and never judged.
- Paced loads that grow with the workers are {SHARES['tenth']:.0%} and {SHARES['half']:.0%} of the replies/s of Tokio with 64 connections for each
  worker, from two trials before the first round. All runtimes get the same rate.
- The jumping load has {LOW:,} requests/s for 50 ms, then {HIGH:,} for each worker for 50 ms. If the client is late with more
  than 1% of the requests at some number of workers, that number has no verdict, for any runtime.
- Go has no server for the irregular long requests.
- **The early set** asks whether the new core gains from more workers as Tokio does. It has {EARLY['rounds']} rounds, no Go,
  {', '.join(map(str, EARLY['workers']))} workers and the cells marked below, in which every worker is busy. {BETWEEN} workers run in the closed loop
  only, in case the client is too weak for 16. All other rules are the same.
  - The gain is the replies/s or operations/s with N workers against one worker in the same round. The new core gains as
    Tokio does if the median of its gain divided by that of Tokio is at least {AS_GOOD} in every job. It gains less if that is
    below {AS_GOOD} in every job and {AGREE:.0%} of the rounds agree. Otherwise the cell is open. It also is where the new core
    differs from itself by {CLEAR}% or more, or the client was the limit. Jobs on different processors count alike, because each
    is compared with itself.
  - If it gains less, a lock is the limit from this on: a queue of tasks or the table of sources, if {HELD:.0%} of the operations
    find it held. The event queue, if a worker waits there for {WAITED:.0%} of its time. The largest one goes into the design
    before stage 2. If none does, no lock is split, and the reason is looked for elsewhere.
  - The word of offers is written rarely enough with less than {FEW_WRITES} writes for each reply.
  - One accept task starts all connections, so with every runtime they begin on one worker. Ritsu also runs with all of
    them kept there, which is what it does if nobody spreads them.
- Counters and traces come from separate runs after the last round. No time is ever taken from them.
"""


def cells(workers, rates):
    """Name, workers, connections, load, mode and background tasks of every socket cell."""
    found = []
    for w in workers:
        def add(name, conns, load, mode="plain", noisy=1):
            found.append({"name": name, "workers": w, "conns": conns, "load": load, "mode": mode, "noisy": noisy})
        add("closed, 64 each", 64 * w, "closed")
        if w >= 4:
            add("closed, 64", 64, "closed")
        add("closed, 1,000", 1000, "closed")
        if w >= 8:
            add("closed, 5,000", 5000, "closed")
        add("5,000/s, 64", 64, "5000")
        add("20,000/s, 64", 64, "20000")
        if w >= 8:
            add("20,000/s, 1,000", 1000, "20000")
        if w >= 4:
            for share in SHARES:
                add(f"a {share} of the maximum, 64 each", 64 * w, str(rates.get((w, share), 0)))
        if w >= 2:
            add("one blocked worker", 64, "5000", "block")
        if w >= 8:
            add("half of the workers blocked", 64, "5000", "block", w // 2)
        add("jumping load", 1000, f"{LOW}-{HIGH * w}")
        add("one long request in 200", 64, "20000", "spike200")
        add("one long request in 2,000", 64, "20000", "spike2000")
    return found


def small(workers):
    """Name, test and workers of the tests without sockets."""
    return [(name, test.format(w), w) for w in workers for name, test in (
        ("spawn and join, one task", "spawn-1"), ("spawn and join, every worker", "spawn-each-{}"),
        ("ping-pong, one pair", "ping-pong"), ("ping-pong, a pair for each worker", "ping-pong-each-{}"),
        ("channel, 8 to 8", "channel-8-8"))]


# ---- The machine ----

def read(path, default=""):
    try:
        return Path(path).read_text().strip()
    except OSError:
        return default


def numbers(text):
    """CPUs of a list such as 0-3,8."""
    found = []
    for part in filter(None, text.split(",")):
        low, _, high = part.partition("-")
        found += range(int(low), int(high or low) + 1)
    return found


def cores(allowed=None, root="/sys/devices/system"):
    """Physical cores with their CPUs, NUMA node and last cache, in the order of their first CPU."""
    allowed = set(os.sched_getaffinity(0)) if allowed is None else set(allowed)
    nodes = {cpu: int(path.name[4:]) for path in Path(root, "node").glob("node[0-9]*") for cpu in numbers(read(path / "cpulist"))}
    found = {}
    for cpu in sorted(allowed):
        base = Path(root, "cpu", f"cpu{cpu}")
        siblings = numbers(read(base / "topology/thread_siblings_list")) or [cpu]
        cache = next((read(path / "shared_cpu_list") for path in sorted(base.glob("cache/index*")) if read(path / "level") == "3"), "")
        found.setdefault(tuple(siblings), {"cpus": [], "node": nodes.get(cpu, 0), "cache": cache})["cpus"].append(cpu)
    return list(found.values())


class Small(Exception):
    pass


def place(machine, workers):
    """CPUs of the server and of the client. The first core is left to the system and this script."""
    node = [core for core in machine if core["node"] == machine[0]["node"]]
    if len(node) < workers + 1:
        raise Small(f"{workers} workers need {workers + 1} cores of one NUMA node, there are {len(node)}")
    server = [core["cpus"][0] for core in node[1:workers + 1]]
    # The last cores share the least cache with the server.
    left = [core for core in machine if core not in node[:workers + 1]]
    if len(left) < 0.75 * workers:
        raise Small(f"{workers} workers leave {len(left)} cores for the client, too few for any load")
    chosen = left[-(math.ceil(1.3 * workers) + 1):]
    return server, sorted(cpu for core in chosen for cpu in core["cpus"])


def describe():
    """What a reader has to know about the machine."""
    info = {"kernel": " ".join(os.uname()), "time": time.strftime("%Y-%m-%d %H:%M:%S UTC", time.gmtime())}
    if not LINUX:
        return info
    cpuinfo = read("/proc/cpuinfo")
    lines = json.loads(baseline.run("lscpu", "-J"))["lscpu"]
    listed = {line["field"].rstrip(":"): line["data"] for line in lines}
    machine = cores()
    info |= {
        "processor": listed.get("Model name", "unknown"),
        "hypervisor": listed.get("Hypervisor vendor", "none"),
        "virtual": "hypervisor" in cpuinfo,
        "product": " ".join(filter(None, (read("/sys/class/dmi/id/sys_vendor"), read("/sys/class/dmi/id/product_name")))),
        "logical_cpus": sum(len(core["cpus"]) for core in machine),
        "physical_cores": len(machine),
        "threads_per_core": max(len(core["cpus"]) for core in machine),
        "numa_nodes": len({core["node"] for core in machine}),
        "last_level_caches": len({core["cache"] for core in machine}),
        "governor": read("/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor", "not visible"),
        "boost": read("/sys/devices/system/cpu/cpufreq/boost", "") or read("/sys/devices/system/cpu/intel_pstate/no_turbo", "not visible"),
        "idle": " ".join([read("/sys/devices/system/cpu/cpuidle/current_driver", "no driver"),
                          *(read(path) for path in sorted(Path("/sys/devices/system/cpu/cpu0/cpuidle").glob("state*/name")))]),
        "memory_gib": round(int(re.search(r"MemTotal:\s+(\d+)", read("/proc/meminfo"))[1]) / 2**20, 1),
        "mitigations": {path.name: path.read_text().strip() for path in Path("/sys/devices/system/cpu/vulnerabilities").glob("*")
                        if "Mitigation" in path.read_text()},
        "steal_since_boot": round(share_stolen({"all": [0, 0, 0]}, ticks())["all"][1], 5),
    }
    return info


def ticks(groups=None):
    """Busy, stolen and all ticks of each group of CPUs."""
    groups, found = groups or {}, {"all": [0, 0, 0]} | {name: [0, 0, 0] for name in groups or {}}
    for line in read("/proc/stat").splitlines():
        if not line.startswith("cpu"):
            break
        name, *fields = line.split()
        # user nice system idle iowait irq softirq steal
        fields = list(map(int, fields[:8]))
        values = sum(fields) - fields[3] - fields[4] - fields[7], fields[7], sum(fields)
        wanted = ["all"] if name == "cpu" else [group for group, cpus in groups.items() if int(name[3:]) in cpus]
        for group in wanted:
            found[group] = [a + b for a, b in zip(found[group], values)]
    return found


def share_stolen(before, after):
    """For each group the busy and the stolen part of the time."""
    found = {}
    for name, now in after.items():
        spent = [b - a for a, b in zip(before.get(name, [0, 0, 0]), now)]
        found[name] = spent[0] / max(spent[2], 1), spent[1] / max(spent[2], 1)
    return found


def on_each(cpus, work):
    """Runs work(start) on each of these CPUs at the same time and returns the answers. Start waits for all."""
    context = multiprocessing.get_context("fork")
    start, queues, children = context.Barrier(len(cpus)), [], []

    def child(cpu, queue):
        os.sched_setaffinity(0, {cpu})
        gc.disable()
        queue.put(work(start))

    for cpu in cpus:
        queues.append(context.Queue())
        children.append(context.Process(target=child, args=(cpu, queues[-1])))
    for process in children:
        process.start()
    found = [queue.get(timeout=120) for queue in queues]
    for process in children:
        process.join()
    return found


def together(cpus, repeats=3, count=2_000_000):
    """Seconds of a fixed loop on each of these CPUs while it runs on all of them. The fastest of some repeats."""
    def work(start):
        times = []
        for _ in range(repeats):
            start.wait()
            begin = time.perf_counter()
            for _ in range(count):
                pass
            times.append(time.perf_counter() - begin)
        return min(times)
    return on_each(cpus, work)


def gaps(cpus, seconds=3):
    """For each CPU the part of the time that a loop did not run, and its longest pause in microseconds. This also
    finds what a host takes without telling the kernel. Interrupts are shorter than the limit."""
    def work(start):
        start.wait()
        clock = time.perf_counter
        begin = last = clock()
        lost = longest = 0.0
        while last < begin + seconds:
            now = clock()
            if now - last > 20e-6:
                lost += now - last
                longest = max(longest, now - last)
            last = now
        return lost / seconds, longest * 1e6
    return on_each(cpus, work)


def late(cpus, count=500):
    """For each CPU the p50 and p99 of the microseconds by which it wakes up late from a sleep of a millisecond."""
    def work(start):
        start.wait()
        found = []
        for _ in range(count):
            begin = time.perf_counter()
            time.sleep(0.001)
            found.append((time.perf_counter() - begin - 0.001) * 1e6)
        found.sort()
        return found[count // 2], found[int(count * 0.99)]
    return on_each(cpus, work)


def doubts(machine, tries=5):
    """Why this machine cannot be measured. Asked before a set, so it does not depend on any runtime."""
    found = []
    cpus = [cpu for core in machine for cpu in core["cpus"]]
    if len(machine[0]["cpus"]) > 1:
        # The threads that the kernel names have to share a core, and other cores must not.
        for core, other in list(zip(machine, machine[1:]))[:3]:
            alone = together(core["cpus"][:1], tries)[0]
            pair = together(core["cpus"][:2], tries)[0] / alone
            apart = together([core["cpus"][0], other["cpus"][0]], tries)[0] / alone
            print(f"CPUs {core['cpus']} at once are slower by {pair:.2f}, on two cores by {apart:.2f}")
            if pair < 1.3 or apart > 1.15:
                found.append("its cores are not what the kernel says")
    lost = gaps(cpus)
    print("Part of the time that a loop on all CPUs lost: " + ", ".join(f"{cpu}: {part:.2%}" for cpu, (part, _) in zip(cpus, lost)))
    print(f"Median {statistics.median(part for part, _ in lost):.2%}, longest pause {max(longest for _, longest in lost):.0f} us")
    if statistics.median(part for part, _ in lost) > MOST_STEAL or max(part for part, _ in lost) > 5 * MOST_STEAL:
        found.append("something else runs on its CPUs")
    for name, chosen in (("4 CPUs", cpus[1:5]), ("all CPUs", cpus)):
        times = late(chosen)
        print(f"Late from a sleep of 1 ms on {name}: p50 {statistics.median(half for half, _ in times):.0f} us, "
              f"p99 {statistics.median(most for _, most in times):.0f} us, on the worst CPU {max(most for _, most in times):.0f} us", flush=True)
    return sorted(set(found))


def works(*command):
    """Whether a tool works here, and what it says."""
    try:
        done = subprocess.run(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=60)
    except (OSError, subprocess.TimeoutExpired) as error:
        return f"no: {error}"
    text = [line.strip() for line in done.stdout.splitlines() if line.strip()]
    return ("yes: " if done.returncode == 0 else f"no, exit {done.returncode}: ") + " / ".join(text[:14])[:900]


def probe(options):
    """What this machine offers: its cores, whether they are shared, how equal and how undisturbed they are."""
    info, machine = describe(), cores()
    print(json.dumps(info, indent=1))
    print(baseline.run("lscpu"))
    print(baseline.run("lscpu", "-e"))
    cpus = [cpu for core in machine for cpu in core["cpus"]]
    alone = {cpu: together([cpu])[0] for cpu in cpus}
    fastest = min(alone.values())
    print("\nA fixed loop on each CPU alone, relative to the fastest:\n" + ", ".join(f"{cpu}: {time / fastest:.3f}" for cpu, time in alone.items()))
    print(f"Slowest {max(alone.values()) / fastest:.3f}, median {statistics.median(alone.values()) / fastest:.3f}")
    # A virtual machine can hide that two CPUs are threads of one core. Two loops at once tell.
    first = cpus[0]
    slowdown = {cpu: max(a / alone[first], b / alone[cpu]) for cpu in cpus[1:] for a, b in [together([first, cpu])]}
    shared = [cpu for cpu, ratio in slowdown.items() if ratio > 1.25]
    print(f"\nBeside CPU {first} at the same time, slower by: " + ", ".join(f"{cpu}: {ratio:.2f}" for cpu, ratio in slowdown.items()))
    print(f"CPUs that share the core of CPU {first}: {shared or 'none'}. lscpu says {[c for c in machine[0]['cpus'] if c != first] or 'none'}")
    before = ticks()
    begin = time.monotonic()
    loaded = together(cpus, repeats=1, count=200_000_000)
    busy, stolen = share_stolen(before, ticks())["all"]
    ratios = [time / 100 / alone[cpu] for time, cpu in zip(loaded, cpus)]
    print(f"\nAll {len(cpus)} CPUs busy for {time.monotonic() - begin:.0f} s: {busy:.1%} busy, {stolen:.2%} stolen. "
          f"Slower than alone by {min(ratios):.2f} to {max(ratios):.2f}, median {statistics.median(ratios):.2f}")
    print("\nperf stat:", works("sudo", "perf", "stat", "-a", "-e", "cycles,instructions,cache-misses", "sleep", "1"))
    print("perf lock:", works("sudo", "perf", "lock", "contention", "-a", "-b", "sleep", "1"))
    print("bpftrace:", works("sudo", "bpftrace", "-e", "tracepoint:lock:contention_begin { @n = count(); } interval:s:1 { exit(); }"))
    print(f"Processor: {info['processor']}, {info['product'] or 'no product name'}")
    print(f"\nReasons not to measure here: {', '.join(doubts(machine)) or 'none'}")
    print("\nPlacement")
    for w in (1, 2, 4, 6, 7, 8, 12, 16):
        try:
            print(w, "workers:", dict(zip(("server", "client"), place(machine, w))))
        except Small as error:
            print(error)
    return 0


# ---- Samples ----

def program_of(runtime):
    return CORE if runtime == AGAIN else runtime


def split_time(pid):
    """Seconds of a process in its own code and in the kernel."""
    fields = read(f"/proc/{pid}/stat").rpartition(")")[2].split()
    tick = os.sysconf("SC_CLK_TCK")
    return (int(fields[11]) / tick, int(fields[12]) / tick) if fields else (0, 0)


def counted_by(server):
    """The counters of the core since its start."""
    server.send("counts")
    _, lines = server.expect("counted")
    return {line[1]: int(line[2]) for line in lines if line[0] == "count"}


def sample(cell, runtime, options, trace=None, counters=False, *, server_command=None):
    """One server and one client. Returns the metrics of the sample."""
    workers, conns, closed = cell["workers"], cell["conns"], cell["load"] == "closed"
    server_cpus, client_cpus = options.place(workers)
    mode, name = ("one", "ritsu") if runtime == ONE else (cell["mode"], program_of(runtime))
    settings = ["env", f"BASELINE_NOISY={cell['noisy']}"]
    warm = LONG_WARM if conns >= 1000 else WARM
    payload, window = cell.get("payload", PAYLOAD), cell.get("window", WINDOW)
    children = []
    try:
        command = server_command or workload_program(options, "server", name, counters)
        server = defaults.Child(server_cpus, *settings, *command, workers, payload, mode)
        children.append(server)
        address, _ = server.expect("listening")
        threads = len(client_cpus) if client_cpus else 2
        load = cell.get("client_load", cell["load"])
        client = defaults.Child(client_cpus, CLIENT, address[0], conns, payload, load, warm, window, min(threads, conns))
        children.append(client)
        client.expect("connected")
        server.send("noise")
        pid = server.process.pid
        tracing = trace(pid) if trace else None
        client.send("go")
        client.expect("begin")
        first = counted_by(server) if counters else {}
        groups = {"server": server_cpus or [], "client": client_cpus or []}
        host, before, split = ticks(groups), baseline.cpu_time(pid), split_time(pid)
        client.expect("end")
        last = counted_by(server) if counters else {}
        if tracing and tracing.poll() is None:
            tracing.kill()
            raise defaults.Failure("the trace went on after the window")
        used, after, host = baseline.cpu_time(pid) - before, split_time(pid), share_stolen(host, ticks(groups))
        _, lines = client.expect("done")
        text = tracing.communicate(timeout=60)[0] if tracing else ""
    finally:
        for child in children:
            child.close()
    found = {line[0]: list(map(float, line[1:])) for line in lines}
    replies = max(found["replies"][0], 1)
    row = {
        "per_second": found["replies"][0] * 1000 / window,
        "fewest_of_a_connection": found["replies"][1], "most_of_a_connection": found["replies"][2],
        "cpu_us": used / 1000 / replies,
        "cpu_kernel_us": (after[1] - split[1]) * 1e6 / replies,
        "busy_workers": used / 1e6 / window,
        # With the work that the kernel did there for others, such as receiving.
        "server_cpus_busy": host["server"][0] * len(server_cpus or []),
        "p50_us": found["latency"][1], "p99_us": found["latency"][2], "p999_us": found["latency"][3], "max_us": found["latency"][4],
        "mean_us": found["average"][0], "p90_us": found["average"][1],
        "client_busiest": max(found["busy"]), "client_mean": statistics.mean(found["busy"]),
        "client_lag_us": found["lag"][2] if not closed else 0.0,
        "drift": abs(found["halves"][0] - found["halves"][1]) / replies * 2 if closed else 0.0,
        "steal": host["all"][1],
        # The part of the requests that were sent less than 25 us after the one before.
        "together": found["arrivals"][1],
    }
    row["counts"] = float(row["client_lag_us"] <= MOST_LAG and row["steal"] <= MOST_STEAL and row["drift"] <= MOST_DRIFT
                          and (not closed or row["client_busiest"] <= MOST_BUSY))
    if "client_load" in cell:
        row["counts"] = float(row["counts"] and row["busy_workers"] >= 1.8 and row["fewest_of_a_connection"] > 0
                              and len(found["busy"]) == 2 and all(0 < busy <= MOST_BUSY for busy in found["busy"]))
    if trace:
        return row, text
    if counters:
        # Both for the window only, without the warm-up.
        return row, {name: last[name] - first[name] for name in last}, replies
    return row


def workload_program(options, kind, runtime, counters=False):
    if runtime in PUBLIC[2:]:
        if counters or options.replacement is None:
            raise ValueError('public workloads need a prebuilt replacement and no prototype counters')
        return [options.replacement / kind, 'ritsu']
    return baseline.program(kind, runtime, counters)


def small_sample(test, workers, runtime, options):
    """Nanoseconds of one operation, CPUs in use and sleeps."""
    where = [] if runtime == "go" else ["inside"]
    before = ticks()
    values = baseline.pinned(options.place(workers)[0], *workload_program(options, "bench", program_of(runtime)), *where, test, workers, MICRO_WINDOW)
    steal = share_stolen(before, ticks())["all"][1]
    return dict(zip(("ns", "busy_workers", "sleeps_per_second"), values)) | {"steal": steal, "counts": float(steal <= MOST_STEAL)}


# Time that threads of the server waited for locks in the kernel, and their calls of futex. A thread that
# has nothing to do also waits in futex, so its time says something only in a closed loop.
LOCKS = """
tracepoint:lock:contention_begin /pid == %d/ { @since[tid] = nsecs; }
tracepoint:lock:contention_end /@since[tid]/ {
  $waited = nsecs - @since[tid];
  @kernel_waits = count(); @kernel_ns = sum($waited); @by[kstack(16)] = sum($waited); delete(@since[tid]);
}
tracepoint:syscalls:sys_enter_futex /pid == %d && (args.op & 127) %% 9 == 0/ { @futex[tid] = nsecs; }
tracepoint:syscalls:sys_exit_futex /@futex[tid]/ {
  $slept = nsecs - @futex[tid];
  @futex_waits = count(); @futex_ns = sum($slept); delete(@futex[tid]);
}
interval:ms:%d { exit(); }
END { clear(@since); clear(@futex); }
"""


# Whose lock it was follows from the innermost function that is known here.
OWNERS = (("event_queue", r"^(ep_|do_epoll|__ep_|epoll|eventpoll)"), ("futex", r"futex"),
          ("scheduler", r"^(try_to_wake_up|ttwu|__schedule|schedule|raw_spin_rq|.*rq_lock|newidle|sched_|load_balance)"),
          ("network", r"^(tcp|__tcp|inet|ip_|__ip|sock|__sock|lock_sock|release_sock|skb|__skb|net|__net|dev|__dev|loopback|process_backlog|sk_|__inet)"))


def by_owner(text):
    """Nanoseconds that threads waited for locks of the kernel, by the part that owns the lock."""
    found = dict.fromkeys([name for name, _ in OWNERS] + ["other"], 0)
    for stack, time in re.findall(r"@by\[(.*?)\]: (\d+)", text, re.S):
        frames = [line.strip().partition("+")[0] for line in stack.strip().splitlines()]
        owner = next((name for frame in frames for name, pattern in OWNERS if re.search(pattern, frame)), "other")
        found[owner] += int(time)
    return found


TRACED_MS = 500


def locks(cell, runtime, options):
    def trace(pid):
        script = LOCKS % (pid, pid, TRACED_MS)
        # Attaching takes one or two seconds, so this begins late in the warm-up or in the window. The load is the same.
        return subprocess.Popen(["sudo", "bpftrace", "-e", script], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    row, text = sample(cell, runtime, options, trace=trace)
    replies = row["per_second"] * TRACED_MS / 1000
    values = {name: int(match[1]) if (match := re.search(rf"@{name}: (\d+)", text)) else None
              for name in ("kernel_waits", "kernel_ns", "futex_waits", "futex_ns")}
    if all(value is None for value in values.values()):
        raise RuntimeError("bpftrace saw nothing: " + text.strip()[-300:])
    owners = by_owner(text)
    if abs(sum(owners.values()) - (values["kernel_ns"] or 0)) > 0.02 * (values["kernel_ns"] or 0) + 1000:
        raise RuntimeError(f"the waits do not add up: {owners}, but {values['kernel_ns']} in all")
    values |= {f"kernel_ns_{owner}": time for owner, time in owners.items()}
    waits = {f"trace_{name}_per_reply": (value or 0) / max(replies, 1) for name, value in values.items()}
    # The time that a worker had for a reply.
    return waits | {"trace_worker_ns_per_reply": cell["workers"] * 1e9 / max(row["per_second"], 1)}


def spawn_counts(workers):
    """Counters of the new core for each spawn and join, while every worker does that. Without the start."""
    home = baseline.HOME / "target" / "scaling"
    build = ["cargo", f"+{baseline.RUST}", "build", "-q", "--locked", "--release", "-p", "ritsu-core-proto", "--features", "counters",
             "--example", "scaling", "--target-dir", str(home)]
    subprocess.run(build, cwd=baseline.ROOT.parent, check=True)

    def total(times):
        text = baseline.run(home / "release/examples/scaling", workers, "spawn-everywhere", times)
        return {name: int(value) for name, value in (line.split(",") for line in text.split())}
    few, many = total(200_000), total(1_200_000)
    return {f"count_{name}_per_reply": (many[name] - few[name]) / 1_000_000 for name in many}


# ---- The set ----

class Set:
    """Everything that a run has to know."""
    def __init__(self, options):
        self.machine = cores() if LINUX else []
        self.shared = options.shared
        self.replacement = getattr(options, 'replacement', None)

    def place(self, workers):
        if not LINUX:
            return None, None
        if self.shared:
            # Only to test the script on a small machine: all CPUs of each core for one side.
            half = max(1, len(self.machine) // 2)
            sides = [[cpu for core in part for cpu in core["cpus"]] for part in (self.machine[:half], self.machine[half:])]
            return sides[0], sides[1]
        return place(self.machine, workers)


def possible(workers, options):
    found = []
    for w in workers:
        try:
            options.place(w)
        except Small as error:
            print(f"Without {w} workers: {error}", flush=True)
        else:
            found.append(w)
    if not found:
        raise SystemExit("This machine is too small. Use --shared to try the script only.")
    return found


def build(prototype_counters=True):
    baseline.build()
    baseline.build_prototypes([CORE])
    if prototype_counters:
        baseline.build_prototypes([CORE], counters=True)


def trial(workers, options):
    """Rates for the loads that grow with the workers, from Tokio."""
    rates = {}
    for w in workers:
        if w >= 4:
            cell = {"name": "trial", "workers": w, "conns": 64 * w, "load": "closed", "mode": "plain", "noisy": 1}
            most = statistics.median(sample(cell, "tokio", options)["per_second"] for _ in range(2))
            for share, part in SHARES.items():
                rates[w, share] = max(1000, round(most * part / 1000) * 1000)
    return rates


def run(arguments):
    started = time.monotonic()
    arguments.out.mkdir(parents=True, exist_ok=True)
    options = Set(arguments)
    workers = possible(arguments.workers, options)
    if LINUX and not arguments.shared and (reasons := doubts(options.machine)):
        raise SystemExit(f"Not measured, because {' and '.join(reasons)}.")
    info = describe() | {"commit": arguments.commit, "scripts": os.environ.get("GITHUB_SHA", "the same"), "workers": workers, "shared": arguments.shared,
                         "placement": {w: dict(zip(("server", "client"), options.place(w))) for w in workers}}
    public = options.replacement is not None
    if public:
        if list(workers) != list(arguments.workers) or not arguments.quick or arguments.early:
            raise ValueError('public set requires all requested worker counts, ordinary samples and no prototype counters')
        info['arms'] = PUBLIC
    (arguments.out / "plan.md").write_text(
        'Public predecessor, Tokio and the exact public candidate including its same-binary repeat. Ordinary set samples only.\n'
        if public else plan_text())
    (arguments.out / "machine.json").write_text(json.dumps(info, indent=1))
    if not public:
        build(not arguments.quick)
    rates = {} if arguments.early else trial(workers, options)
    info["rates"] = {f"{w} {share}": rate for (w, share), rate in rates.items()}
    (arguments.out / "machine.json").write_text(json.dumps(info, indent=1))
    todo = [("socket", cell) for cell in cells(workers, rates)] + [("small", case) for case in small(workers)]
    if arguments.early:
        todo = [(kind, item) for kind, item in todo if (item["name"] if kind == "socket" else item[0]) in EARLY["cells"]]
        todo = [(kind, item) for kind, item in todo if kind == "socket" or item[2] != BETWEEN]
    measured = {(item["name"], item["workers"]) for kind, item in todo if kind == "socket"}
    if arguments.only:
        todo = [(kind, item) for kind, item in todo if re.search(arguments.only, item["name"] if kind == "socket" else item[0])]
    failures, longest, complete = 0, 0.0, 0
    deadline = started + arguments.minutes * 60
    with open(arguments.out / "samples.csv", "w", newline="") as file:
        writer = csv.writer(file, lineterminator="\n")
        writer.writerow(("cell", "workers", "runtime", "round", "metric", "value"))

        def store(name, w, runtime, number, row):
            writer.writerows((name, w, runtime, number, metric, f"{value:.6g}") for metric, value in row.items())
            file.flush()

        for number in range(arguments.rounds):
            begin = time.monotonic()
            if number and begin + longest > deadline:
                print(f"The time is up after {number} complete rounds", flush=True)
                break
            for kind, item in todo:
                name, w = (item["name"], item["workers"]) if kind == "socket" else (item[0], item[2])
                runtimes = list(PUBLIC if public else EARLY["runtimes"] if arguments.early else RUNTIMES)
                if kind == "socket" and item["mode"].startswith("spike") and "go" in runtimes:
                    runtimes.remove("go")
                if kind == "socket" and w > 1 and name in ("closed, 1,000", "20,000/s, 1,000"):
                    runtimes.append(ONE)
                turn = number % len(runtimes)
                for runtime in runtimes[turn:] + runtimes[:turn]:
                    try:
                        row = sample(item, runtime, options) if kind == "socket" else small_sample(item[1], w, runtime, options)
                    except (defaults.Failure, subprocess.SubprocessError, KeyError) as error:
                        failures += 1
                        print(f"FAILED {name}, {w} workers, {runtime}, round {number}: {error}", flush=True)
                    else:
                        store(name, w, runtime, number, row)
            complete += 1
            longest = max(longest, time.monotonic() - begin)
            print(f"Round {number + 1}: {longest:.0f} s, {(time.monotonic() - started) / 60:.1f} min in all", flush=True)
        if not arguments.quick:
            for cell in cells(workers, rates):
                if (cell["name"], cell["workers"]) not in measured:
                    continue
                if cell["name"] in (*TRACED, "5,000/s, 64"):
                    try:
                        _, counted, replies = sample(cell, CORE, options, counters=True)
                        store(cell["name"], cell["workers"], CORE, "counters",
                              {f"count_{name}_per_reply": value / replies for name, value in counted.items()})
                    except (defaults.Failure, subprocess.SubprocessError) as error:
                        print(f"No counters for {cell['name']}, {cell['workers']} workers: {error}", flush=True)
                if cell["name"] in TRACED and LINUX and not arguments.no_trace:
                    for runtime in EARLY["runtimes"] if arguments.early else RUNTIMES:
                        try:
                            store(cell["name"], cell["workers"], runtime, "trace", locks(cell, runtime, options))
                        except (defaults.Failure, subprocess.SubprocessError, RuntimeError, OSError) as error:
                            print(f"No trace of {runtime}, {cell['workers']} workers: {error}", flush=True)
            if arguments.early:
                for w in (w for w in workers if w != BETWEEN):
                    try:
                        store("spawn and join, every worker", w, CORE, "counters", spawn_counts(w))
                    except (subprocess.SubprocessError, OSError, ValueError, RuntimeError) as error:
                        failures += 1
                        print(f"No counters for spawn, {w} workers: {error}", flush=True)
    info |= {"minutes": round((time.monotonic() - started) / 60, 1), "failures": failures, "complete_rounds": complete}
    if LINUX:
        info["steal_of_the_run"] = describe()["steal_since_boot"]
    (arguments.out / "machine.json").write_text(json.dumps(info, indent=1))
    if not public:
        (arguments.out / "report.md").write_text(report_text([arguments.out]))
    return int(failures > 0)


# ---- The report ----

HIGHER = {"per_second"}


def measured(folders):
    """A job that refused its machine leaves no samples."""
    for folder in folders:
        if not (folder / "samples.csv").exists():
            print(f"{folder.name} measured nothing", file=sys.stderr)
    return [folder for folder in folders if (folder / "samples.csv").exists()]


def load(folder):
    """Values by cell, workers and runtime, then metric, then round."""
    table, extra = {}, {}
    with open(folder / "samples.csv", newline="") as file:
        for row in csv.DictReader(file):
            place = row["cell"], int(row["workers"]), row["runtime"]
            if row["round"].isdigit():
                table.setdefault(place, {}).setdefault(row["metric"], {})[int(row["round"])] = float(row["value"])
            else:
                extra.setdefault(place, {})[row["metric"]] = float(row["value"])
    return table, extra


def verdict(table, cell, workers, ours, theirs, metric):
    """better, worse, open or why there is no verdict, and the median ratio."""
    if ours == CORE and theirs != AGAIN and (cell, workers, AGAIN) in table:
        _, itself = verdict(table, cell, workers, CORE, AGAIN, metric)
        if itself is None or abs(itself - 1) * 100 >= CLEAR:
            return "no verdict", None
    a, b = (table.get((cell, workers, name), {}) for name in (ours, theirs))
    pairs = [a[metric][n] / b[metric][n] for n in sorted(a.get(metric, {}).keys() & b.get(metric, {}).keys())
             if a["counts"][n] and b["counts"][n] and b[metric][n]]
    if len(pairs) < FEWEST:
        return "no verdict", None
    ratio, enough = statistics.median(pairs), math.ceil(AGREE * len(pairs))
    up = ratio >= 1 + CLEAR / 100 and sum(pair > 1 for pair in pairs) >= enough
    down = ratio <= 1 - CLEAR / 100 and sum(pair < 1 for pair in pairs) >= enough
    if not up and not down:
        return "open", ratio
    return "better" if up == (metric in HIGHER) else "worse", ratio


def middle(table, place, metric):
    values = table.get(place, {}).get(metric, {})
    return statistics.median(values.values()) if values else None


def show(value):
    return "" if value is None else f"{value:,.0f}" if abs(value) >= 100 else f"{value:.3g}"


def judged(cell, small_cell):
    if small_cell:
        return ("ns",)
    return ("per_second", "cpu_us", "p99_us") if cell.startswith("closed") else ("cpu_us", "p99_us", "p999_us")


NAMES = {"per_second": "replies/s", "cpu_us": "CPU of a reply, us", "p50_us": "p50, us", "p99_us": "p99, us", "p999_us": "p99.9, us", "ns": "ns"}


def order(places):
    names = list(dict.fromkeys(cell for cell, _ in places))
    return sorted(set(places), key=lambda place: (names.index(place[0]), place[1]))


def heading(folder, info, table):
    rounds = max((len(values["counts"]) for values in table.values()), default=0)
    lines = [f"- **{folder.name}**: {info.get('processor', 'unknown processor')}, {info.get('product', '')}, {info.get('physical_cores')} cores with "
             f"{info.get('threads_per_core')} threads, {info.get('numa_nodes')} NUMA nodes, {info.get('last_level_caches')} last caches, "
             f"{'virtual' if info.get('virtual') else 'not known to be virtual'}, governor {info.get('governor')}, "
             f"{info.get('steal_of_the_run', 0):.2%} stolen since boot. Commit {info.get('commit')}, scripts {info.get('scripts', 'the same')}, {rounds} rounds, "
             f"{info.get('minutes')} minutes, {info.get('failures')} failed samples."]
    if info.get("shared"):
        lines.append("  **This run only tests the script.** Workers and client share cores, so no number means anything.")
    return lines


def spread_text(jobs):
    """How far the medians of the jobs are apart, before anyone looks at a ratio."""
    lines = ["### Spread between the jobs", "", f"Highest median of a job above the lowest, in percent. More than {SPREAD} is bold.", "",
             "| Cell | Workers | Metric | " + " | ".join(RUNTIMES) + " |", "| --- | ---: | --- |" + " ---: |" * len(RUNTIMES)]
    everything = []
    for cell, w in order([place[:2] for table in jobs for place in table]):
        for metric in judged(cell, any("ns" in table.get((cell, w, "tokio"), {}) for table in jobs)):
            texts = []
            for name in RUNTIMES:
                values = [value for table in jobs if (value := middle(table, (cell, w, name), metric))]
                apart = (max(values) / min(values) - 1) * 100 if len(values) > 1 else None
                everything += [apart] if apart is not None else []
                texts.append("" if apart is None else f"**{apart:.0f}**" if apart > SPREAD else f"{apart:.0f}")
            lines.append(f"| {cell} | {w} | {NAMES[metric]} | " + " | ".join(texts) + " |")
    if everything:
        lines[3:3] = [f"Median {statistics.median(everything):.0f}%, a tenth is above {sorted(everything)[int(len(everything) * .9)]:.0f}%.", ""]
    return lines + [""]


def final(jobs, cell, w, other, metric):
    """The side on which all jobs agree, and their ratios."""
    found = [verdict(table, cell, w, CORE, other, metric) for table in jobs]
    ratios = "/".join(f"{ratio:.2f}" for _, ratio in found if ratio is not None)
    sides = {side for side, _ in found}
    if "no verdict" in sides:
        return f"no verdict{', ' + ratios if ratios else ''}"
    return (sides.pop() if len(sides) == 1 else "jobs disagree") + ", " + ratios


def speed(table, place):
    """Replies or operations a second by round, of the samples that count."""
    values = table.get(place, {})
    found = values.get("per_second") or {n: 1e9 / ns for n, ns in values.get("ns", {}).items()}
    return {n: value for n, value in found.items() if values["counts"].get(n)}


def gains(table, cell, workers, runtime):
    one, many = speed(table, (cell, 1, runtime)), speed(table, (cell, workers, runtime))
    return {n: many[n] / one[n] for n in one.keys() & many.keys()}


def gain(table, cell, workers):
    """as Tokio, less, open or why there is no verdict, and the median of our gain divided by that of Tokio."""
    ours, theirs, again = (gains(table, cell, workers, name) for name in (CORE, "tokio", AGAIN))
    pairs = [ours[n] / theirs[n] for n in ours.keys() & theirs.keys()]
    itself = [ours[n] / again[n] for n in ours.keys() & again.keys()]
    if len(pairs) < FEWEST or len(itself) < FEWEST:
        return "too few samples", None
    ratio = statistics.median(pairs)
    if abs(statistics.median(itself) - 1) * 100 >= CLEAR:
        return "differs from itself", ratio
    if ratio >= AS_GOOD:
        return "as Tokio", ratio
    return ("less" if sum(pair < 1 for pair in pairs) >= math.ceil(AGREE * len(pairs)) else "open"), ratio


def gain_text(loaded):
    """The answer of the early set, over all jobs."""
    names = [folder.name for folder, _, _, _ in loaded]
    lines = ["## What more workers gain", "", "Speed against one worker, medians of the rounds in each job. The last columns divide the gain of the "
             "new core by that of Tokio.", "", "| Cell | Workers | New core | Tokio | Ritsu | " + " | ".join(names) + " | All jobs |",
             "| --- | ---: | ---: | ---: | ---: |" + " --- |" * (len(names) + 1)]
    places = order([(cell, w) for _, _, table, _ in loaded for cell, w, name in table if name == AGAIN and w > 1])
    for cell, w in places:
        shown = []
        for name in (CORE, "tokio", "ritsu"):
            medians = [statistics.median(found.values()) for _, _, table, _ in loaded if (found := gains(table, cell, w, name))]
            shown.append("/".join(f"{value:.1f}" for value in medians))
        found = [gain(table, cell, w) for _, _, table, _ in loaded]
        sides = {side for side, _ in found}
        answer = sides.pop() if len(sides) == 1 else "open"
        lines.append(f"| {cell} | {w} | " + " | ".join(shown) + " | "
                     + " | ".join(side + (f", {ratio:.2f}" if ratio else "") for side, ratio in found) + f" | **{answer}** |")
    lines += ["", "Which lock it could be, for the new core from separate runs. The queues and the table of sources: the part of the operations "
              "that found the lock held. The event queue and the rest of the kernel: the part of its time that a worker waited.", "",
              "| Job | Cell | Workers | Queues | Sources | Event queue | Rest of the kernel | Writes of the word of offers | The limit |",
              "| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |"]
    for folder, _, _, extra in loaded:
        for (cell, w, name), values in extra.items():
            if name != CORE or "count_locks_per_reply" not in values:
                continue
            time = values.get("trace_worker_ns_per_reply")
            events = values["trace_kernel_ns_event_queue_per_reply"] / time if time else None
            rest = values["trace_kernel_ns_per_reply"] / time - events if time else None
            parts = {"queues": values["count_contended_per_reply"], "sources": values["count_sources_contended_per_reply"], "event queue": events}
            most = {name: part / (WAITED if name == "event queue" else HELD) for name, part in parts.items() if part is not None}
            top = max(most, key=most.get)
            writes = values.get("count_offers_per_reply", 0) + values.get("count_withdraws_per_reply", 0)
            lines.append(f"| {folder.name} | {cell} | {w} | " + " | ".join("" if part is None else f"{part:.2%}" for part in (*parts.values(), rest))
                         + f" | {writes:.4f}{'' if writes < FEW_WRITES else ', too many'} | {top if most[top] >= 1 else 'none of the three'} |")
    return lines + [""]


def report_text(folders):
    lines = ["# Many workers", ""]
    loaded = [(folder, json.loads((folder / "machine.json").read_text()), *load(folder)) for folder in measured(folders)]
    if any(name == AGAIN for _, _, table, _ in loaded for _, _, name in table):
        lines += gain_text(loaded)
    kinds = list(dict.fromkeys(info.get("processor", "unknown processor") for _, info, _, _ in loaded))
    for kind in kinds:
        chosen = [part for part in loaded if part[1].get("processor", "unknown processor") == kind]
        jobs = [table for _, _, table, _ in chosen]
        lines += [f"## {kind}", ""]
        for folder, info, table, _ in chosen:
            lines += heading(folder, info, table)
        lines.append("")
        if len(jobs) < JOBS:
            lines += [f"**{len(jobs)} of {JOBS} jobs. No verdict stands yet.**", ""]
        if len(jobs) > 1:
            lines += spread_text(jobs)
        places = order([place[:2] for table in jobs for place in table])
        names = [name for name in (*RUNTIMES, ONE, AGAIN) if any(place[2] == name for table in jobs for place in table)]
        lines += ["### The new core", "", "Medians of the jobs. Ratios are the new core divided by the other one, one for each job.", "",
                  "| Cell | Workers | Metric | " + " | ".join(names) + " | Against Tokio | Against Ritsu | Against itself |",
                  "| --- | ---: | --- |" + " ---: |" * len(names) + " --- | --- | --- |"]

        def value(place, metric):
            values = [found for table in jobs if (found := middle(table, place, metric)) is not None]
            return statistics.median(values) if values else None

        for cell, w in places:
            for metric in judged(cell, value((cell, w, "tokio"), "ns") is not None):
                rare = metric == "p999_us" and (cell == "5,000/s, 64" or "blocked" in cell)
                texts = ["not judged" if rare else final(jobs, cell, w, other, metric) for other in ("tokio", "ritsu")]
                lines.append(f"| {cell} | {w} | {NAMES[metric]} | " + " | ".join(show(value((cell, w, name), metric)) for name in names)
                             + " | " + " | ".join(texts) + " | " + "/".join(
                                 f"{ratio:.2f}" for table in jobs if (ratio := verdict(table, cell, w, CORE, AGAIN, metric)[1])) + " |")
        lines += ["", "### Scaling", "", "Replies/s of closed loops, and operations/s of the small tests, for each worker, "
                  "relative to the smallest number of workers. A star marks closed loops in which the client was the limit in most samples.", ""]
        scaled = ("closed, 64 each", "closed, 1,000", "spawn and join, every worker", "ping-pong, a pair for each worker")
        counts = sorted({w for cell, w in places if cell in scaled})
        lines += ["| Cell | Runtime | " + " | ".join(map(str, counts)) + " |", "| --- | --- |" + " ---: |" * len(counts)]
        for cell in scaled:
            for name in RUNTIMES:
                rate = {w: value((cell, w, name), "per_second") or (1 / ns if (ns := value((cell, w, name), "ns")) else None) for w in counts}
                star = {w: "*" if (value((cell, w, name), "client_busiest") or 0) > MOST_BUSY else "" for w in counts}
                first = next((rate[w] / w for w in counts if rate[w]), None)
                if first:
                    lines.append(f"| {cell} | {name} | " + " | ".join(f"{rate[w] / w / first:.2f}{star[w]}" if rate[w] else "" for w in counts) + " |")
        lines += ["", "### How the requests arrived", "", "The part that the client sent less than 25 us after the request before, median of all samples.", "",
                  "| Cell | Workers | Part |", "| --- | ---: | ---: |"]
        for cell, w in places:
            parts = [part for table in jobs for (name, workers, _), values in table.items() if (name, workers) == (cell, w)
                     for part in values.get("together", {}).values()]
            if parts:
                lines.append(f"| {cell} | {w} | {statistics.median(parts):.2f} |")
        lines += ["", "### Samples that do not count", "", "| Job | Cell | Workers | Runtime | Samples | Busiest client thread | Lag p99, us | Halves differ by | Steal |",
                  "| --- | --- | ---: | --- |" + " ---: |" * 5]
        for folder, _, table, _ in chosen:
            for (cell, w, name), values in table.items():
                if number := sum(not ok for ok in values["counts"].values()):
                    lines.append(f"| {folder.name} | {cell} | {w} | {name} | {number} | " + " | ".join(
                        show(max(values[key].values())) if key in values else "" for key in ("client_busiest", "client_lag_us", "drift", "steal")) + " |")
        extras = [(folder.name, place, values) for folder, _, _, extra in chosen for place, values in extra.items()]
        if extras:
            keys = sorted({key for _, _, values in extras for key in values})
            lines += ["", "### Counters and waits, from separate runs", "", "For each reply. Times of these runs are not used.", "",
                      "| Job | Cell | Workers | Runtime | Values |", "| --- | --- | ---: | --- | --- |"]
            lines += [f"| {job} | {cell} | {w} | {name} | " + ", ".join(
                f"{key.removeprefix('count_').removeprefix('trace_').removesuffix('_per_reply').replace('_', ' ')} {values[key]:.3g}"
                for key in keys if key in values) + " |" for job, (cell, w, name), values in extras]
        lines.append("")
    return "\n".join(lines) + "\n"


def plan_text(workers=WORKERS):
    lines = ["## Rules, fixed before the run", "", PLAN, "| Cell | Workers | Connections | Load | Background | Early set |", "| --- | --- | --- | --- | --- | --- |"]
    early = lambda name: "yes" if name in EARLY["cells"] else ""
    listed = {}
    for cell in cells(workers, {}):
        listed.setdefault(cell["name"], []).append(cell)
    for name, group in listed.items():
        conns = sorted({cell["conns"] for cell in group})
        load = "closed loop" if group[0]["load"] == "closed" else "see above" if group[0]["load"] == "0" or "-" in group[0]["load"] else f"{int(group[0]['load']):,} requests/s"
        noise = "" if group[0]["mode"] == "plain" else "a long one computes for 1 to 5 ms" if group[0]["mode"].startswith("spike") else "blocks for 50 ms, then sleeps for 50 ms"
        lines.append(f"| {name} | {', '.join(str(cell['workers']) for cell in group)} | {', '.join(map(str, conns))} | {load} | {noise} | {early(name)} |")
    for name in dict.fromkeys(case[0] for case in small(workers)):
        lines.append(f"| {name} | {', '.join(map(str, workers))} | | | | {early(name)} |")
    return "\n".join(lines) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("work", choices=("plan", "probe", "run", "report"))
    parser.add_argument("folders", nargs="*", type=Path)
    parser.add_argument("--out", type=Path, default=Path("multicore-results"))
    parser.add_argument("--minutes", type=float, default=60, help="no round starts that would end later")
    parser.add_argument("--early", action="store_true", help="the smaller set")
    parser.add_argument("--rounds", type=int)
    parser.add_argument("--workers", type=lambda text: [int(part) for part in text.split(",")], )
    parser.add_argument("--only", default="", help="regular expression for the cells")
    parser.add_argument("--commit", default="unknown")
    parser.add_argument("--shared", action="store_true", help="only test the script on a machine that is too small")
    parser.add_argument("--quick", action="store_true", help="without counters and traces")
    parser.add_argument("--no-trace", action="store_true")
    options = parser.parse_args()
    options.rounds = options.rounds or (EARLY["rounds"] if options.early else ROUNDS)
    options.workers = options.workers or list(EARLY["workers"] if options.early else WORKERS)
    if options.work == "plan":
        print(plan_text())
    elif options.work == "probe":
        return probe(options)
    elif options.work == "report":
        print(report_text(options.folders))
    else:
        return run(options)
    return 0


if __name__ == "__main__":
    sys.exit(main())
