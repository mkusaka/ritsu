"""Large downloads through hyper, on Ritsu and on Tokio.

    python3 perf/receive.py plan
    python3 perf/receive.py counts [--variants A,B]
    python3 perf/receive.py plain|tls|distance [--host N] [--rounds N] [--variants A,B] [--out DIR]
    python3 perf/receive.py report DIR [--csv FILE]

Counts are calls, allocations and heap. They hardly depend on the load of the machine.
System calls need Linux and strace. The other groups measure time and need a quiet
Linux host with four CPUs. Plan prints the scenarios and the rule, which were fixed
before the first run. Report joins the samples of all hosts, DIR/receive-GROUP-HOST.
"""
import argparse
import csv
import os
from pathlib import Path
import resource
import statistics
import subprocess
import sys
import tempfile

import defaults
from socket_calls import counts as strace_counts

ROOT = Path(__file__).resolve().parent
HOME = ROOT / "receive"
RELEASE = Path(os.environ.get("CARGO_TARGET_DIR", HOME / "target")) / "release"
RUST = os.environ.get("BASELINE_RUST", "1.101.0")
LINUX = sys.platform.startswith("linux")
GIB = 1 << 30
# The first one is the reference. +near puts a connection and its consumer on one worker.
VARIANTS = ("tokio", "ritsu", "ritsu+near", "own-256+near", "thread-256+near", "direct-256+near", "direct-256")
# Name, protocol, settings of hyper, connections, GiB of a sample.
SCENES = {
    "plain": [(f"{protocol}, {n}", protocol, "default", n, 4) for protocol in ("h1", "h2") for n in (1, 4)],
    "tls": [(f"{protocol}, {n}", protocol, "default", n, 2) for protocol in ("h1-tls", "h2-tls") for n in (1, 4)],
    "distance": [(f"h2-tls, 1, {settings}", "h2-tls", settings, 1, 0.25) for settings in (
        "default", "adaptive", "window=8388608:16777216", "window=16777216:33554432",
        "window=16777216:33554432,frame=1048576")],
}
DISTANT = ("tokio", "ritsu+near")
PLAN = f"""\
- Each sample is a new process that downloads the bytes over loopback and drops them. The
  time starts after 4 MiB on each connection. The CPU time is that of the whole client.
- The server is the same Tokio program for all clients. It has two threads on CPUs of its
  own, and the client has two worker threads on two others.
- The order of the variants rotates with the round and the host.
- **Good enough:** the median of the ratios to Tokio within a round is at least 0.95 for the
  throughput and at most 1.05 for the CPU time per GiB, on every host. **Misses:** one of
  the two fails on every host. Anything else is unclear.
- Distance delays every packet on loopback by 10 ms, so a round trip takes 20 ms, with
  packets of 1,500 bytes and no memory of earlier connections in the kernel. It compares
  settings of hyper and has no verdict.
"""


FAILURES = []


def failed(what, error):
    """Say so and go on. The program ends with an error."""
    FAILURES.append(what)
    print(f"FAILED {what}: {error}", flush=True)


def run(*command, **options):
    return subprocess.run(list(map(str, command)), check=True, text=True,
                          stdout=subprocess.PIPE, **{"timeout": 300, **options}).stdout


class Server:
    def __init__(self, protocol, cpus):
        self.file = tempfile.NamedTemporaryFile()
        pin = ["taskset", "-c", ",".join(map(str, cpus))] if cpus else []
        self.process = subprocess.Popen([*pin, RELEASE / "server", protocol, self.file.name],
                                        stdout=subprocess.PIPE, text=True)
        self.place = (self.process.stdout.readline().strip(), self.file.name)

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.process.kill()
        self.process.wait()
        self.process.stdout.close()
        self.file.close()


def build():
    run("cargo", f"+{RUST}", "build", "--locked", "--release", "--bins", cwd=HOME)


def table(head, rows):
    print("\n| " + " | ".join(head) + " |\n|" + " --- |" + " ---: |" * (len(head) - 1))
    for row in rows:
        print("| " + " | ".join(map(str, row)) + " |")


def tally(variant, protocol, server):
    """Calls at the socket and at hyper for one GiB."""
    lines = run(RELEASE / "tally", variant, protocol, *server.place).splitlines()
    found = {name: tuple(map(int, rest)) for name, *rest in csv.reader(lines)}
    (reads, received, empty), (writes, _, _) = found["received"], found["sent"]
    (delivered, plain, _), (allocations, _, _) = found["delivered"], found["heap"]
    # Only TLS has a place between the socket and the adapter. A record adds 22 bytes.
    upper = [f"{(received - plain) // 22:,}", f"{delivered:,}", f"{plain // delivered:,}"] if delivered else [""] * 3
    return [f"{reads:,}", f"{received // reads:,}", f"{empty:,}", *upper, f"{writes:,}", f"{allocations:,}"]


def count(name, variant, protocol, server, places, heap, calls):
    places.append([name, *tally(variant, protocol, server)])
    lines = run(RELEASE / "memory", variant, protocol, *server.place).splitlines()
    values = dict(line.split(",") for line in lines)
    heap.append([name] + [f"{int(values[key]):,}" for key in ("idle", "stalled", "cancelled")])
    if not LINUX:
        return
    found = []
    # The difference leaves out the start and the first bytes.
    for size in (GIB // 4, GIB // 2):
        with tempfile.NamedTemporaryFile() as log:
            run("strace", "-f", "-qq", "-c", "-o", log.name, RELEASE / "client", variant, protocol,
                "default", *server.place, 1, size)
            found.append(strace_counts(Path(log.name)))
    per_gib = {call: 4 * (count - found[0].get(call, [0])[0]) for call, (count, _) in found[1].items()}
    reads = sum(per_gib.get(call, 0) for call in ("recvfrom", "read", "recvmsg"))
    others = sorted(((n, call) for call, n in per_gib.items() if n >= 100), reverse=True)
    calls.append([name, f"{sum(per_gib.values()):,}", f"{reads:,}", f"{GIB // max(reads, 1):,}",
                  ", ".join(f"{call} {n:,}" for n, call in others if call != "recvfrom")])


def counts(options):
    build()
    calls, heap, places = [], [], []
    for protocol in ("h1", "h2", "h1-tls", "h2-tls"):
        with Server(protocol, None) as server:
            for variant in options.variants:
                name = f"{protocol}, {variant}"
                try:
                    count(name, variant, protocol, server, places, heap, calls)
                except subprocess.SubprocessError as error:
                    failed(name, error)
    table(("Per GiB, one connection", "Socket reads", "Bytes each", "Empty reads", "Records", "TLS reads", "Bytes each",
           "Socket writes", "Allocations"), places)
    if calls:
        table(("System calls per GiB, one connection", "All", "Reads", "Bytes per read", "Others from 100 on"), calls)
    table(("Heap bytes per connection", "Idle after 4 MiB", "Body not consumed", "After a drop"), heap)


def plan(_):
    print("## Scenarios and rule, fixed before the run\n\n" + PLAN)
    print("| Group | Protocol | Settings of hyper | Connections | GiB |\n| --- | --- | --- | ---: | ---: |")
    for group, scenes in SCENES.items():
        for _, protocol, settings, connections, size in scenes:
            print(f"| {group} | {protocol} | {settings} | {connections} | {size} |")
    print("\nVariants: " + ", ".join(VARIANTS))


def sample(variant, scene, server, cpus):
    _, protocol, settings, connections, size = scene
    pin = ["taskset", "-c", ",".join(map(str, cpus))] if cpus else []
    before = resource.getrusage(resource.RUSAGE_CHILDREN)
    seconds = float(run(*pin, RELEASE / "client", variant, protocol, settings, *server.place, connections,
                        int(size * GIB), timeout=120))
    after = resource.getrusage(resource.RUSAGE_CHILDREN)
    user, system = after.ru_utime - before.ru_utime, after.ru_stime - before.ru_stime
    return {"mib_per_second": size * 1024 / seconds, "cpu_ms_per_gib": (user + system) * 1000 / size,
            "user_ms_per_gib": user * 1000 / size, "cpus": (user + system) / seconds,
            "sleeps_per_gib": (after.ru_nvcsw - before.ru_nvcsw) / size}


def measure(options):
    if not options.prebuilt:
        build()
    group = options.command
    variants = options.variants if options.variants != VARIANTS or group != "distance" else DISTANT
    cpus = defaults.cpu_sets()
    print(f"server CPUs {cpus[0]}, client CPUs {cpus[1]}", flush=True)
    options.out.mkdir(parents=True, exist_ok=True)
    delay = "tc qdisc {} dev lo root netem delay 10ms limit 100000"
    if group == "distance":
        # One lost packet of 64 KiB, the size on loopback, would slow a whole transfer
        # down, and the kernel would remember that for the next one.
        run("sudo", *"ip link set lo mtu 1500".split())
        run("sudo", *"sysctl -w net.ipv4.tcp_no_metrics_save=1".split())
        run("sudo", *delay.format("add").split())
    try:
        with open(options.out / "samples.csv", "w", newline="") as file:
            writer = csv.writer(file)
            writer.writerow(("scenario", "variant", "round", "metric", "value"))
            for scene in SCENES[group]:
                with Server(scene[1], cpus[0]) as server:
                    for number in range(options.rounds):
                        turn = (number + options.host) % len(variants)
                        for variant in variants[turn:] + variants[:turn]:
                            try:
                                found = sample(variant, scene, server, cpus[1])
                            except subprocess.SubprocessError as error:
                                failed(f"{scene[0]} {variant} round {number}", error)
                                continue
                            for metric, value in found.items():
                                writer.writerow((scene[0], variant, number, metric, f"{value:.6g}"))
                            file.flush()
                print(f"{scene[0]}: done", flush=True)
    finally:
        if group == "distance":
            run("sudo", *delay.format("del").split())


def report(options):
    values, order, hosts = {}, {}, {}
    for path in sorted(options.root.glob("receive-*/samples.csv")):
        host = path.parent.name.rsplit("-", 1)[1]
        with open(path, newline="") as file:
            for row in csv.DictReader(file):
                order.setdefault(row["scenario"], {})[row["variant"]] = None
                hosts.setdefault(row["scenario"], {})[host] = None
                key = row["scenario"], row["metric"], row["variant"], host
                values.setdefault(key, {})[row["round"]] = float(row["value"])
    lines, summary = [], []
    for scene, variants in order.items():
        for variant in variants:
            def over_hosts(metric):
                return [statistics.median(values[scene, metric, variant, host].values()) for host in hosts[scene]]

            def ratios(metric):
                pairs = [(values[scene, metric, variant, host], values[scene, metric, "tokio", host]) for host in hosts[scene]]
                return [statistics.median(ours[n] / theirs[n] for n in ours if n in theirs) for ours, theirs in pairs]
            speed, cost = ratios("mib_per_second"), ratios("cpu_ms_per_gib")
            good = [a >= 0.95 and b <= 1.05 for a, b in zip(speed, cost)]
            verdict = "good enough" if all(good) else "misses" if not any(good) else "unclear"
            if variant == "tokio" or scene.count(",") > 1:
                verdict = ""
            medians = {metric: statistics.median(over_hosts(metric)) for metric in (
                "mib_per_second", "cpu_ms_per_gib", "user_ms_per_gib", "cpus", "sleeps_per_gib")}
            span = lambda found: f"{min(found):.2f} to {max(found):.2f}"
            lines.append((scene, variant, f"{medians['mib_per_second']:,.0f}", span(speed),
                          f"{medians['cpu_ms_per_gib']:,.0f}", span(cost), f"{medians['user_ms_per_gib']:,.0f}",
                          f"{medians['cpus']:.2f}", f"{medians['sleeps_per_gib']:,.0f}", verdict))
            for host in hosts[scene]:
                for metric in medians:
                    found = sorted(values[scene, metric, variant, host].values())
                    summary.append((scene, variant, host, metric, *(f"{v:.6g}" for v in (
                        found[0], statistics.median(found), found[-1]))))
    print("Medians of the hosts. A ratio to Tokio is the median within a round, lowest to highest host.\n")
    print("| Scenario | Variant | MiB/s | Ratio | CPU ms/GiB | Ratio | User ms/GiB | CPUs in use | Sleeps/GiB | Rule |")
    print("| --- | --- |" + " ---: |" * 7 + " --- |")
    for line in lines:
        print("| " + " | ".join(line) + " |")
    if options.csv:
        with open(options.csv, "w", newline="") as file:
            writer = csv.writer(file)
            writer.writerow(("scenario", "variant", "host", "metric", "lowest", "median", "highest"))
            writer.writerows(summary)


def main():
    parser = argparse.ArgumentParser()
    commands = parser.add_subparsers(dest="command", required=True)
    names = lambda text: tuple(text.split(","))
    commands.add_parser("plan").set_defaults(run=plan)
    for name in ("counts", *SCENES):
        command = commands.add_parser(name)
        command.set_defaults(run=counts if name == "counts" else measure)
        if name != "counts":
            command.add_argument("--prebuilt", action="store_true", help="Use the existing release server and client")
        command.add_argument("--variants", type=names, default=VARIANTS)
        command.add_argument("--host", type=int, default=0)
        command.add_argument("--rounds", type=int, default=5)
        command.add_argument("--out", type=Path, default=Path("results"))
    command = commands.add_parser("report")
    command.set_defaults(run=report)
    command.add_argument("root", type=Path)
    command.add_argument("--csv", type=Path)
    options = parser.parse_args()
    options.run(options)
    return bool(FAILURES)


if __name__ == "__main__":
    sys.exit(main())
