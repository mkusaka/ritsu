"""One baseline of Ritsu against Tokio, smol and Go.

    python3 perf/baseline.py counts [--out DIR]

Counts are allocations, live bytes, sizes, system calls and the size of the
smallest program. They do not depend on the load of the machine. On Linux,
Ritsu's are checked against baseline/limits.csv. Exits with 1 if one of them
grew. System calls need Linux and strace.

Elsewhere the numbers are only printed. The standard library of macOS allocates
each mutex on its first use and that of Linux does not, so they differ.

To accept a new number, change its limit in the same commit and say why. A new
compiler can change the size of a future without any change in the source.
"""
import argparse
import csv
import os
from pathlib import Path
import socket
import statistics
import subprocess
import sys
import tempfile

from socket_calls import counts as strace_counts

ROOT = Path(__file__).resolve().parent
HOME = ROOT / "baseline"
RELEASE = HOME / "target" / "release"
LIMITS = HOME / "limits.csv"
RUST = os.environ.get("BASELINE_RUST", "1.101.0")
RUNTIMES = ("ritsu", "tokio", "smol", "go")
RUST_RUNTIMES = RUNTIMES[:3]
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


def allocations():
    """Rows of metric, runtime and value."""
    lines = []
    for work in (["spawn"], ["wake"], ["message"], ["http"], ["size"],
                 ["memory", "ritsu"], ["memory", "ritsu-local"],
                 ["memory", "tokio"], ["memory", "smol"]):
        lines += run(RELEASE / "counts", *work, timeout=600).splitlines()
    lines += run(RELEASE / "baseline-go", "counts", timeout=600).splitlines()
    return [(metric, runtime, float(value)) for metric, runtime, value in csv.reader(lines)]


def talk(address, message, count):
    """Send a request, wait for its reply and repeat on the same connection."""
    with socket.create_connection(address) as peer:
        peer.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        for _ in range(count):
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
        with socket.create_connection(address) as peer:
            peer.shutdown(socket.SHUT_WR)
            if peer.recv(1):
                raise RuntimeError("unexpected data")


def traced(runtime, work, count):
    """Calls of a whole process that did the work `count` times."""
    program = [RELEASE / "baseline-go", "probe"] if runtime == "go" else [RELEASE / "probe", runtime]
    with tempfile.TemporaryDirectory() as directory:
        output = Path(directory) / "counts"
        command = ["strace", "-f", "-qq", "-c", "-o", output, *program, work, count]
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


def system_calls():
    """Median of three differences between N and 2N operations."""
    rows, details = [], []
    for work, metric in WORK.items():
        for runtime in RUNTIMES:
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


def check(rows):
    """Print every metric beside its limit. Return the broken ones."""
    with open(LIMITS, newline="") as file:
        limits = {row["metric"]: float(row["limit"]) for row in csv.DictReader(file)}
    table = {}
    for metric, runtime, value in rows:
        table.setdefault(metric, {})[runtime] = value
    broken = []
    print("\n| Count | " + " | ".join(RUNTIMES) + " | Limit for ritsu |")
    print("| --- |" + " ---: |" * (len(RUNTIMES) + 1))
    for metric, values in table.items():
        limit, value = limits.pop(metric, None), values.get("ritsu")
        over = limit is not None and value > limit
        if over:
            broken.append(f"{metric} is {value:.3f}, over its limit of {limit}")
        note = "none" if limit is None else f"**{show(limit)}, broken**" if over else show(limit)
        print(f"| {metric} | " + " | ".join(show(values.get(name)) for name in RUNTIMES) + f" | {note} |")
    for metric in limits:
        broken.append(f"{metric} has a limit but was not measured")
    return broken if LINUX else []


def counts(options):
    build()
    rows, details = allocations(), []
    if LINUX:
        found, details = system_calls()
        rows += found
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
    for line in broken:
        print(f"\nFAILED: {line}")
    return bool(broken)


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("group", choices=["counts"])
    parser.add_argument("--out", type=Path, default=Path("baseline-results"))
    options = parser.parse_args()
    return counts(options)


if __name__ == "__main__":
    sys.exit(main())
