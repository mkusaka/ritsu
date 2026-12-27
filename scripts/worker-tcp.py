"""Measure fixed and migrating loopback endpoints after sampling host load."""
from contextlib import ExitStack
import csv
import socket
import selectors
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


def server_ticks(pid):
    # The command name can contain spaces. Fields 14 and 15 follow state.
    fields = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
    return int(fields[11]) + int(fields[12])


def scheduler_sample(pid):
    result = {}
    for task in Path(f"/proc/{pid}/task").iterdir():
        try:
            runtime, _, slices = (task / "schedstat").read_text().split()
        except FileNotFoundError:
            # The helper may retire between listing tasks and sampling.
            return {}
        result[task.name] = int(runtime), int(slices)
    return result


def idle_delta(first, last):
    if not first or first.keys() != last.keys():
        return -1, -1
    return tuple(sum(last[key][i] - first[key][i] for key in first) for i in (0, 1))


def wave(clients, index):
    frames = [(index * len(clients) + i).to_bytes(8, "little") for i in range(len(clients))]
    start = time.monotonic_ns()
    for client, frame in zip(clients, frames):
        client.sendall(frame)
    for client, expected in zip(clients, frames):
        actual = b""
        while len(actual) < 8:
            part = client.recv(8 - len(actual))
            if not part:
                raise RuntimeError("truncated echo")
            actual += part
        if actual != expected:
            raise RuntimeError("misrouted echo")
    return time.monotonic_ns() - start


def many(binary, name, number):
    with subprocess.Popen([binary, f"--many-{name}"], stdout=subprocess.PIPE, text=True) as server:
        try:
            with ExitStack() as stack:
                ready = stack.enter_context(selectors.DefaultSelector())
                ready.register(server.stdout, selectors.EVENT_READ)
                if not ready.select(10):
                    raise TimeoutError("server did not bind")
                marker, port = server.stdout.readline().strip().split(",")
                if marker != "listening":
                    raise ValueError(marker)
                clients = []
                for _ in range(128):
                    client = stack.enter_context(socket.create_connection(("127.0.0.1", int(port)), 5))
                    client.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
                    clients.append(client)
                wave(clients, 0)
                time.sleep(0.05)
                initial = scheduler_sample(server.pid)
                before = server_ticks(server.pid)
                start = time.monotonic_ns()
                time.sleep(15)
                idle = time.monotonic_ns() - start
                active = server_ticks(server.pid)
                final = scheduler_sample(server.pid)
                runtime, slices = idle_delta(initial, final)
                print("idle", name, number, idle, len(initial), len(final), active - before,
                      runtime, slices, sep=",", flush=True)
                samples = sorted(wave(clients, i) for i in range(1, 256))
                finish = server_ticks(server.pid)
                wave(clients, 256)
                if server.wait(timeout=5):
                    raise RuntimeError("server failed")
                print("many", name, number, 128, 255, idle, active - before, finish - active,
                      samples[127], samples[252], sep=",", flush=True)
        finally:
            if server.poll() is None:
                server.kill()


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
        print("server_ticks_per_second", os.sysconf("SC_CLK_TCK"))
        print("case,name,round,idle_ns,threads_before,threads_after,idle_ticks,runtime_ns,timeslices")
        print("case,name,round,sockets,waves,idle_ns,idle_ticks,busy_ticks,p50_wave_ns,p99_wave_ns")
        modes = ["worker", "ritsu", "tokio"]
        for number in range(len(modes)):
            for name in modes:
                many(binary, name, number)
            modes.append(modes.pop(0))
    else:
        {"--parked": parked, "--loaded": loaded}.get(binary, report)(result.stdout)


if __name__ == "__main__":
    main(sys.argv[1])
