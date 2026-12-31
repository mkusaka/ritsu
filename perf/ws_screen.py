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
from collections import Counter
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
ROUNDS = 10
ARCHES = ('x86_64', 'aarch64')
DECIDED_HOSTS = 2  # on each architecture
VALID_ROUNDS = 8  # of ROUNDS. A round with a peer over its limit counts for no arm.
WINDOW = 3_000_000_000
FIELDS = ('arch', 'host', 'case', 'round', 'arm', 'messages', 'messages_s',
          'cpu_ns_message', 'p99_ns', 'client_cpu_fraction', 'launch_p99_ns')
METRICS = {'messages_s': (.97, 1.03), 'cpu_ns_message': (.97, 1.03), 'p99_ns': (.95, 1.05)}


class LateStart(Exception):
    """The controller missed the start of the window. Nothing was measured."""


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


def wait_until(when, spin=0):
    """Sleep, but not in the last `spin` nanoseconds."""
    delay = when - spin - time.monotonic_ns()
    if delay > 0:
        time.sleep(delay / 1e9)
    while time.monotonic_ns() < when:
        pass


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
            now = time.monotonic_ns()
            due = start + interval * turn if interval else now
            if due >= end or now >= end:
                break
            wait_until(due, interval // 20)
            # A late reply delays the next launch too. That is latency, not lag of the peer.
            launches.append(time.monotonic_ns() - max(due, now))
            exchange(sock, *pairs[turn % 2], received, depth=depth, due=due, latencies=latencies)
        wait_until(end)
        print(len(latencies), time.monotonic_ns(), time.process_time_ns() - cpu,
              p99(latencies), max(1, p99(launches)), flush=True)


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
        # One CPU, so that the peers have more than the server can use. The second one, on x64
        # the other thread of the same core, stays idle.
        server = start_process(stack, str(cpus[0]), bins[arm], runtime)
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
            raise LateStart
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


def measure(present, candidate, host, cases, smoke):
    if not smoke and os.getenv('GITHUB_ACTIONS') != 'true':
        raise ValueError('measurements run only on GitHub Actions')
    cpus = sorted(os.sched_getaffinity(0))[:4]
    if len(cpus) < 4:
        raise ValueError('need a server CPU, an idle one and two peer CPUs')
    bins = dict(zip(ARMS, (present, candidate, candidate, present)))
    writer = csv.writer(sys.stdout)
    if not smoke:
        writer.writerow(FIELDS)
    for case in cases:
        for turn in range(1 if smoke else ROUNDS):
            # Each odd round mirrors the one before, so each pair of arms swaps order.
            offset = turn // 2 % len(ARMS)
            order = ARMS[offset:] + ARMS[:offset]
            for arm in order[::-1] if turn % 2 else order:
                try:
                    values = sample(bins, arm, case, cpus, smoke)
                except LateStart:
                    # The judge drops the round. The host goes on.
                    print(f'late start, no sample: {case}/{turn}/{arm}', file=sys.stderr)
                    continue
                if not smoke:
                    writer.writerow((platform.machine(), host, case, turn, arm, *values))
                    sys.stdout.flush()


def over_limit(case, arm, row):
    """Whether the peer or the host, not this arm, may have set the result."""
    return row['client_cpu_fraction'] >= .80 or case == 'paced-64' and (
        row['launch_p99_ns'] > 500_000
        or arm in ('present', 'duplicate') and not 1940 <= row['messages_s'] <= 2060)


def load(paths, cases):
    """Samples by cell, round and arm. The same host number in a later file is a new host."""
    rows, contents, runs = {}, set(), Counter()
    rounds = tuple(map(str, range(ROUNDS)))
    for path in paths:
        text = path.read_text()
        if text in contents:
            raise ValueError(f'the same samples twice: {path}')
        contents.add(text)
        reader = csv.DictReader(text.splitlines())
        if reader.fieldnames != list(FIELDS):
            raise ValueError(f'unexpected CSV header: {path}')
        found = set()
        for row in reader:
            arch, host, case, rnd, arm = (row[name] for name in FIELDS[:5])
            found.add((arch, host))
            key = arch, f'{runs[arch, host] + 1}.{host}', case, rnd, arm
            values = {m: float(row[m]) for m in FIELDS[5:]}
            if (key in rows or arch not in ARCHES or case not in cases or rnd not in rounds or arm not in ARMS
                    or not all(math.isfinite(v) and v > 0 for v in values.values())):
                raise ValueError(f'invalid, unexpected or duplicate sample: {key}')
            rows[key] = values
        runs.update(found)
    return rows


def judge(paths, cases=tuple(CASES)):
    """0 if every cell passes, 1 if one fails, else 2. docs/websocket-cost.md has the rules."""
    rows = load(paths, cases)
    ratios = {}
    for cell in sorted({key[:3] for key in rows}):
        bad = {arm: {rnd for rnd in map(str, range(ROUNDS)) if (*cell, rnd, arm) not in rows
                     or over_limit(cell[2], arm, rows[*cell, rnd, arm])} for arm in ARMS}
        left = sorted(set(map(str, range(ROUNDS))).difference(*bad.values()))
        if len(left) < ROUNDS:
            print('/'.join(cell), f'{len(left)} of {ROUNDS} rounds valid, over the peer limit or missing:',
                  ' '.join(f'{arm}={len(lost)}' for arm, lost in bad.items() if lost))
        if len(left) >= VALID_ROUNDS:
            for metric in METRICS:
                ratios[*cell, metric] = {
                    arm: statistics.median(rows[*cell, rnd, arm][metric] / rows[*cell, rnd, 'present'][metric]
                                           for rnd in left) for arm in ARMS[1:]}
    outcome = {'pass': [], 'miss': [], 'undecided': []}
    benefits = set()
    for case, metric in itertools.product(cases, METRICS):
        lo, hi = METRICS[metric]
        more = metric == 'messages_s'
        decided = {arch: [] for arch in ARCHES}
        for (arch, host, _, _), found in sorted(x for x in ratios.items() if x[0][2:] == (case, metric)):
            drift = not lo <= found['duplicate'] <= hi
            if not drift:
                decided[arch].append(found['candidate'])
            print(arch, host, case, metric, 'candidate/tungstenite/duplicate over present:',
                  '/'.join(f'{x:.3f}' for x in found.values()), 'undecided: duplicate drift' if drift else '')
        values = [x for found in decided.values() for x in found]
        enough = all(len(found) >= DECIDED_HOSTS for found in decided.values())
        missed = any(x < lo if more else x > hi for x in values)
        result = 'miss' if missed else 'pass' if enough else 'undecided'
        outcome[result].append((case, metric))
        print(f'{result}: {case} {metric}, decided hosts:',
              ', '.join(f'{arch} {len(found)}' for arch, found in decided.items()))
        # Pacing fixes the messages.
        if result == 'pass' and not (more and case == 'paced-64') and all(
                x >= hi if more else x <= lo for x in values):
            benefits.add(f'{case} {metric}')
    print('benefit on every decided host:', ', '.join(sorted(benefits)) or 'none')
    print('verdict:', ', '.join(f'{len(cells)} {name}' for name, cells in outcome.items()))
    if outcome['undecided']:
        print('repeat:', ','.join(dict.fromkeys(case for case, _ in outcome['undecided'])))
    return 1 if outcome['miss'] else 2 if outcome['undecided'] else 0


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
    for command in (m, j):
        command.add_argument('--cases', default='', help='only these, separated by commas')
    args = parser.parse_args()
    if args.command != 'peer':
        chosen = args.cases.split(',') if args.cases else tuple(CASES)
        if not set(chosen) <= set(CASES):
            parser.error(f'the cases are {",".join(CASES)}')
        args.cases = tuple(case for case in CASES if case in chosen)
    if args.command == 'judge':
        try:
            return judge(args.samples, args.cases)
        except (ValueError, OSError, KeyError, TypeError) as error:
            print(f'no verdict: {error}', file=sys.stderr)
            return 2
    if args.command == 'measure':
        measure(args.present.resolve(), args.candidate.resolve(), args.host, args.cases, args.smoke)
    else:
        peer(args.port, args.case, args.smoke)
    return 0


if __name__ == '__main__':
    sys.exit(main())
