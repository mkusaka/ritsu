#!/usr/bin/env python3
"""Paired Linux WebSocket screen. Only Actions takes timings."""
import argparse
import csv
import itertools
import math
import os
from pathlib import Path
import platform
import select
import socket
import statistics
import struct
import subprocess
import sys
import time
from contextlib import ExitStack

ARMS = ('present', 'candidate', 'tungstenite', 'duplicate')
# size, opcode, incoming frame count, window per peer, interval in ns
CASES = {
    'binary-4': (4, 2, 1, 64, 0),
    'text-64': (64, 1, 1, 64, 0),
    'text-4096-fragments': (4096, 1, 4, 16, 0),
    'binary-65536-fragments': (65536, 2, 4, 4, 0),
    'paced-64': (64, 2, 1, 1, 1_000_000),
}
ROUNDS = 8
WINDOW = 3_000_000_000
FIELDS = ('arch', 'host', 'case', 'round', 'arm', 'messages', 'messages_s',
          'cpu_ns_message', 'p99_ns', 'client_cpu_fraction', 'launch_p99_ns')


def frame(data, opcode, fin, key=b''):
    size = len(data)
    code, length = ((size, b'') if size < 126 else (126, struct.pack('!H', size))
                    if size < 65536 else (127, struct.pack('!Q', size)))
    head = bytes((opcode | (0x80 if fin else 0), code | (0x80 if key else 0))) + length
    if key:
        return head + key + bytes(byte ^ key[i % 4] for i, byte in enumerate(data))
    return head + data


def fixtures(case):
    size, opcode, count, depth, _ = CASES[case]
    for variant in (0, 1):
        requests, replies = [], []
        for index in range(depth):
            token = f'{index:02x}{variant:x}*'.encode('ascii')
            data = token * (size // len(token))
            width = size // count
            for part in range(count):
                key = bytes((index + 1, part + 3, variant + 7, 13))
                requests.append(frame(data[part * width:(part + 1) * width],
                                      opcode if part == 0 else 0, part == count - 1, key))
            replies.append(frame(data, opcode, True))
        yield b''.join(requests), b''.join(replies)


def exchange(sock, req, expected, received, *, depth=1, due=0, latencies=None):
    sock.sendall(req)
    rest = memoryview(received)
    width = len(expected) // depth
    seen = 0
    while rest:
        n = sock.recv_into(rest)
        if not n:
            raise EOFError('echo ended before the full reply')
        rest = rest[n:]
        if latencies is not None:
            complete = (len(expected) - len(rest)) // width
            latencies.extend([time.monotonic_ns() - due] * (complete - seen))
            seen = complete
    if received != expected:
        raise ValueError('wrong echo bytes, opcode or framing')


def p99(values):
    return sorted(values)[math.ceil(len(values) * .99) - 1]


def wait_until(when):
    delay = when - time.monotonic_ns()
    if delay > 0:
        time.sleep(delay / 1e9)


def peer(port, case, smoke):
    _, _, _, depth, interval = CASES[case]
    pairs = list(fixtures(case))
    received = bytearray(len(pairs[0][1]))
    with socket.create_connection(('127.0.0.1', port), timeout=10) as sock:
        sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        for req, reply in pairs:
            exchange(sock, req, reply, received)
        print('ready', flush=True)
        if smoke:
            return
        start = int(input())
        end = start + WINDOW
        wait_until(start)
        cpu = time.process_time_ns()
        latencies, launches = [], []
        for turn in itertools.count():
            due = start + interval * turn if interval else time.monotonic_ns()
            if due >= end or time.monotonic_ns() >= end:
                break
            wait_until(due)
            launched = time.monotonic_ns()
            exchange(sock, *pairs[turn % 2], received, depth=depth, due=due, latencies=latencies)
            launches.append(launched - due)
        wait_until(end)
        print(len(latencies), time.monotonic_ns(), time.process_time_ns() - cpu,
              p99(latencies), p99(launches), flush=True)


def stop(child):
    if child.poll() is None:
        child.kill()
    child.wait()


def start_process(stack, cpu, *args):
    child = stack.enter_context(subprocess.Popen(['taskset', '-c', cpu, *map(str, args)],
                                                 stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                                 text=True))
    stack.callback(stop, child)
    return child


def announcement(child):
    if not select.select([child.stdout], [], [], 15)[0]:
        raise TimeoutError('missing startup line')
    return child.stdout.readline().strip()


def sample(bins, arm, case, cpus, smoke):
    runtime = 'tokio' if arm == 'tungstenite' else 'ritsu'
    with ExitStack() as stack:
        server = start_process(stack, ','.join(map(str, cpus[:2])), bins[arm], runtime)
        port = int(announcement(server))
        peers = [start_process(stack, str(cpu), sys.executable, __file__, 'peer', port, case,
                               *(['--smoke'] if smoke else [])) for cpu in cpus[2:]]
        if any(announcement(child) != 'ready' for child in peers):
            raise ValueError('peer did not verify warmup')
        if smoke:
            if any(child.wait(timeout=15) for child in peers):
                raise ValueError('peer failed')
            print(f'verified {arm}/{case}: two peers, two batches per peer', flush=True)
            return ()
        # Linux process clock: CPUCLOCK_SCHED (2), process rather than thread.
        clock = (~server.pid << 3) | 2
        start = time.monotonic_ns() + 100_000_000
        for child in peers:
            child.stdin.write(f'{start}\n')
            child.stdin.flush()
        wait_until(start - 5_000_000)
        before = time.clock_gettime_ns(clock)
        if time.monotonic_ns() > start:
            raise ValueError('late CPU-window start')
        results = [list(map(int, child.communicate(timeout=WINDOW / 1e9 + 15)[0].split()))
                   for child in peers]
        cpu = time.clock_gettime_ns(clock) - before
        if server.poll() is not None or any(child.returncode for child in peers):
            raise ValueError('server or peer exited early')
        count, end, peer_cpu, latency, launch = zip(*results, strict=True)
        elapsed = max(end) - start
        if any(t - start < WINDOW for t in end) or elapsed > WINDOW * 1.05:
            raise ValueError('invalid measurement window')
        return (sum(count), sum(count) / (elapsed / 1e9), cpu / sum(count),
                max(latency), max(c / (e - start) for c, e in zip(peer_cpu, end)), max(launch))


def measure(present, candidate, host, smoke):
    if not smoke and os.getenv('GITHUB_ACTIONS') != 'true':
        raise ValueError('measurements run only on GitHub Actions')
    cpus = sorted(os.sched_getaffinity(0))[:4]
    if len(cpus) < 4:
        raise ValueError('need two server CPUs and two separate peer CPUs')
    bins = dict(zip(ARMS, (present, candidate, candidate, present)))
    writer = csv.writer(sys.stdout)
    if not smoke:
        writer.writerow(FIELDS)
    for case in CASES:
        for turn in range(1 if smoke else ROUNDS):
            # Each arm takes every position twice and each pair swaps order.
            order = ARMS if turn < 4 else ARMS[::-1]
            offset = turn % 4
            for arm in order[offset:] + order[:offset]:
                values = sample(bins, arm, case, cpus, smoke)
                if not smoke:
                    writer.writerow((platform.machine(), host, case, turn, arm, *values))
                    sys.stdout.flush()


def judge(paths):
    rows = {}
    numeric = FIELDS[5:]
    for path in paths:
        with path.open() as stream:
            reader = csv.DictReader(stream)
            if reader.fieldnames != list(FIELDS):
                raise ValueError(f'unexpected CSV header: {path}')
            for row in reader:
                key = tuple(row[name] for name in FIELDS[:5])
                values = {m: float(row[m]) for m in numeric}
                if key in rows or not all(math.isfinite(v) and v > 0 for v in values.values()):
                    raise ValueError(f'invalid or duplicate sample: {key}')
                rows[key] = values
    arches = ('x86_64', 'aarch64')
    hosts = ('1', '2', '3')
    rounds = tuple(map(str, range(ROUNDS)))
    if rows.keys() != set(itertools.product(arches, hosts, CASES, rounds, ARMS)):
        raise ValueError('incomplete or unexpected sample matrix')
    metrics = ('messages_s', 'cpu_ns_message', 'p99_ns')
    bounds = ((.97, 1.03), (.97, 1.03), (.95, 1.05))
    table = {}
    for arch, case in itertools.product(arches, CASES):
        for metric, (lo, hi) in zip(metrics, bounds, strict=True):
            for arm in ARMS[1:]:
                ratios = []
                for host in hosts:
                    pairs = []
                    for rnd in rounds:
                        cur = rows[arch, host, case, rnd, arm]
                        ref = rows[arch, host, case, rnd, 'present']
                        for row in (cur, ref):
                            if row['client_cpu_fraction'] >= .80 or (case == 'paced-64' and (
                                row['launch_p99_ns'] > 500_000 or not 1940 <= row['messages_s'] <= 2060
                            )):
                                raise ValueError(f'peer could not drive {arch}/{host}/{case}/{rnd}')
                        pairs.append(cur[metric] / ref[metric])
                    ratios.append(statistics.median(pairs))
                if arm == 'duplicate' and not all(lo <= x <= hi for x in ratios):
                    raise ValueError(f'duplicate drift {arch}/{case}/{metric}: {ratios}')
                table[arch, case, metric, arm] = ratios
    missed, benefit = False, set()
    for arch, case in itertools.product(arches, CASES):
        for i, (metric, (lo, hi)) in enumerate(zip(metrics, bounds, strict=True)):
            c, t, d = (table[arch, case, metric, arm] for arm in ARMS[1:])
            print(arch, case, metric, 'candidate/tungstenite/duplicate over present:',
                  ' '.join('/'.join(f'{x:.3f}' for x in v) for v in (c, t, d)))
            if i == 0:
                missed |= min(c) < lo
                better = min(c) >= hi and case != 'paced-64'
            else:
                missed |= max(c) > hi
                better = max(c) <= lo
            if better:
                benefit.add((arch, case, metric))
    reproduced = any((arches[1], case, metric) in benefit for arch, case, metric in benefit
                     if arch == arches[0])
    print('miss' if missed or not reproduced else 'pass')
    return 1 if missed or not reproduced else 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest='command', required=True)
    m = commands.add_parser('measure')
    m.add_argument('present', type=Path)
    m.add_argument('candidate', type=Path)
    m.add_argument('host', type=int, choices=(1, 2, 3))
    m.add_argument('--smoke', action='store_true')
    p = commands.add_parser('peer')
    p.add_argument('port', type=int)
    p.add_argument('case', choices=CASES)
    p.add_argument('--smoke', action='store_true')
    j = commands.add_parser('judge')
    j.add_argument('samples', nargs='+', type=Path)
    args = parser.parse_args()
    if args.command == 'judge':
        try:
            return judge(args.samples)
        except (ValueError, OSError, KeyError, TypeError) as error:
            print(f'no verdict: {error}', file=sys.stderr)
            return 2
    if args.command == 'measure':
        measure(args.present.resolve(), args.candidate.resolve(), args.host, args.smoke)
    else:
        peer(args.port, args.case, args.smoke)
    return 0


if __name__ == '__main__':
    sys.exit(main())
