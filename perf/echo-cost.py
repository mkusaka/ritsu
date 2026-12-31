#!/usr/bin/env python3
"""Count a Linux echo server without counting the peer or its park detector."""
import argparse
from collections import Counter
from importlib.util import module_from_spec, spec_from_file_location
import os
from pathlib import Path
import selectors
import signal
import socket
import subprocess
import sys
import tempfile
import time

spec = spec_from_file_location("cost_map", Path(__file__).with_name("cost-map.py"))
cost = module_from_spec(spec)
sys.modules[spec.name] = cost
spec.loader.exec_module(cost)

CORES = ("ritsu", "tokio", "proto-lazy", "proto-lazy-adaptive", "proto-lazy-shards")
OPS = ("echo", "ws", "timer")
FRAMES = {"ws": (b"\x82\x84\x01\x02\x03\x04\x2b\x28\x29\x2e", b"\x82\x04****")}
PAYLOAD = bytes([42]) * 64
PARK_WAIT = ("ep_poll", "do_epoll_wait", "futex_wait", "__arm64_sys_epoll_", "__x64_sys_epoll_")
BATCH = {"park": 1, "train": 8, "stream": 1024}


def worker_waits(task):
    waits = []
    for thread in task.iterdir():
        try:
            name = (thread / "comm").read_text().strip()
            if name in ("cost-worker", "cost-worker-0", "cost-worker-1"):
                wait = (thread / "wchan").read_text().strip()
                waits.append(wait)
        except FileNotFoundError:
            continue
    return waits


def both_waiting(waits):
    return len(waits) == 2 and all(wait.startswith(PARK_WAIT) for wait in waits)


def parked(task, observations):
    deadline = time.monotonic() + 5
    while time.monotonic() < deadline:
        waits = worker_waits(task)
        if both_waiting(waits):
            observations.update(waits)
            return
        time.sleep(.0001)
    raise RuntimeError(f"did not observe both workers parked in epoll/futex: {waits}")


def exchange(peer, request, reply, batch):
    peer.sendall(request * batch)
    expected = reply * batch
    got = bytearray()
    while len(got) < len(expected):
        chunk = peer.recv(len(expected) - len(got))
        if not chunk:
            raise EOFError("server closed before the complete reply")
        got.extend(chunk)
    if got != expected:
        raise ValueError("bad reply")


def workload(command, core, op, n, mode):
    request, reply = FRAMES.get(op, (PAYLOAD, PAYLOAD))
    observations = Counter()
    with subprocess.Popen([*command, "--server", core, op], stdout=subprocess.PIPE, text=True,
                          start_new_session=True) as server:
        try:
            with selectors.DefaultSelector() as sel:
                sel.register(server.stdout, selectors.EVENT_READ)
                if not sel.select(timeout=30):
                    raise TimeoutError("server did not start")
                marker, pid, port = server.stdout.readline().strip().split(",")
                if marker != "listen":
                    raise ValueError("missing server listener announcement")
            task = Path(f"/proc/{int(pid)}/task")
            with socket.create_connection(("127.0.0.1", int(port)), timeout=10) as peer:
                peer.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
                exchange(peer, request, reply, 1)  # establish the future and warm the connection
                remaining = n
                while remaining:
                    if mode == "park":
                        parked(task, observations)
                    batch = min(remaining, BATCH[mode])
                    exchange(peer, request, reply, batch)
                    remaining -= batch
            if server.wait(timeout=30):
                raise subprocess.CalledProcessError(server.returncode, server.args)
        except BaseException:
            # strace may own a child; terminate the whole sample, not only its tracer.
            try:
                os.killpg(server.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            raise
    return observations


def sample(binary, code, scratch, core, op, mode, n):
    profile, trace = scratch / "callgrind", scratch / "strace"
    waits = workload(["valgrind", "-q", "--tool=callgrind", "--dump-instr=yes", "--error-exitcode=97",
                      f"--callgrind-out-file={profile}", binary], core, op, n, mode)
    locks, ordered = Counter(), Counter()
    with profile.open() as lines:
        exclusive, _, rmw, fence = cost.callgrind(lines, code, lock_calls=locks, ordered_access=ordered)
    trace_waits = workload(["strace", "-fqc", "-o", trace, binary], core, op, n, mode)
    calls = cost.trace_counts(trace.read_text())
    vectors = {"ir": exclusive, "rmw": rmw, "ordered": ordered, "fence": fence,
               "lock-call": locks, "syscall": calls, "park/ir": waits, "park/syscall": trace_waits}
    for kind, data in vectors.items():
        # Sum instantiations with identical demangled names, independent of link addresses.
        rows = Counter()
        for key, count in data.items():
            if count:
                name = cost.HASH.sub("", code[key][0]) if isinstance(key, int) else key
                rows[name] += count
        if kind == "ir" and rows.total() != exclusive.total():
            raise ValueError("incomplete exclusive accounting")
        print(core, op, mode, n, kind, "TOTAL", rows.total(), sep="\t")
        for name, count in rows.most_common():
            print(core, op, mode, n, kind, name, count, sep="\t")
    print(f"verified {core}/{op}/{mode} {n} replies twice; observed park={waits.total() // 2}/{trace_waits.total() // 2}",
          file=sys.stderr, flush=True)
    sys.stdout.flush()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--core", choices=CORES, action="append")
    parser.add_argument("--op", choices=OPS, action="append")
    parser.add_argument("--mode", choices=BATCH, action="append")
    parser.add_argument("--sizes", nargs="+", type=int, default=[256, 512, 1024])
    parser.add_argument("--target-dir", type=Path, help="optional reusable Cargo target directory")
    parser.add_argument("--ref", help="build an archive of this revision instead of the worktree")
    parser.add_argument("--few-cpus", action="store_true", help="enable the prototype's startup CPU check in both builds")
    args = parser.parse_args()
    if sorted(set(args.sizes)) != args.sizes or min(args.sizes) <= 0:
        parser.error("sizes must be positive and increasing")
    cores = args.core or CORES
    with tempfile.TemporaryDirectory(prefix="echo-cost-") as tmp:
        scratch = Path(tmp)
        target = args.target_dir or scratch / "target"
        root = scratch / "source" if args.ref else cost.ROOT
        rev = (cost.archived(args.ref, root, legacy=False) if args.ref else
               cost.run("git", "-C", root, "rev-parse", "HEAD", capture_output=True).stdout.strip() + "+worktree")
        print("#", rev, cost.run("rustc", "+" + cost.toolchain(), "-vV", capture_output=True).stdout.replace("\n", " ").strip())
        if args.few_cpus:
            print("# few-cpus enabled; affinity", sorted(os.sched_getaffinity(0)))
        print("core\top\tmode\tn\tkind\tname\tcount", flush=True)
        for feature, selected in (("cost-map", CORES[:3]), ("echo-cost", CORES[3:])):
            group = [core for core in cores if core in selected]
            if not group:
                continue
            if args.few_cpus:
                feature += ",ritsu-core-proto/few-cpus"
            binary = cost.build(root, target, feature=feature)
            asm = cost.run("objdump", "-dw", "--no-show-raw-insn", "--demangle=rust", binary, capture_output=True).stdout
            code = cost.disassemble(asm.splitlines())
            for core in group:
                for op in args.op or OPS:
                    for mode in args.mode or ("park", "stream"):
                        for n in args.sizes:
                            sample(binary, code, scratch, core, op, mode, n)


if __name__ == "__main__":
    main()
