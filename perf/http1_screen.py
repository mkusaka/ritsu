#!/usr/bin/env python3
"""Paired HTTP request-cost runner; only Actions takes timings."""
import argparse
from collections import Counter
from contextlib import ExitStack
import csv
import itertools
import math
import os
from pathlib import Path
import platform
import select
import socket
import statistics
import subprocess
import sys
import time

ARMS = ('present', 'candidate', 'present2', 'candidate2')  # two builds of each commit
SHAPES = ('get1', 'get10', 'get30', 'post1k', 'reply1k', 'text1')
CASES = tuple(f'{shape}-{mode}' for shape in SHAPES for mode in ('window', 'paced')) + ('get1-serial', 'get1-train')
TEXT_TYPE = b'content-type: text/plain; charset=utf-8\r\n'
H2_CASES = tuple(f'{shape}-{mode}' for shape in ('get1', 'get30', 'post16k', 'reply1k', 'burst100')
                 for mode in ('window', 'paced'))
DEPTH = {'paced': 1, 'window': 16, 'serial': 1, 'train': 32}
ROUNDS = 10
WINDOW = 3_000_000_000
INTERVAL = 1_000_000  # each of two peers offers 1,000 requests/s
FIELDS = ('arch', 'host', 'case', 'round', 'arm', 'requests', 'requests_s',
          'cpu_ns_request', 'p99_ns', 'peer_cpu_fraction', 'launch_p99_ns')
ARCHES = ('x86_64', 'aarch64')
HOSTS = {'paced': 25}  # on each architecture
OTHER_HOSTS = 10
VALID_ROUNDS = 8  # of ROUNDS. A round with a peer over its limit counts for no arm.
METRICS = {'requests_s': (.97, 1.03), 'cpu_ns_request': (.97, 1.03), 'p99_ns': (.95, 1.05)}
HOST_CAP = 1.2  # for one host. A stall of the runner sets a paced p99, so that has none.


def hosts(case):
    return HOSTS.get(case.split('-')[1], OTHER_HOSTS)


class LateStart(Exception):
    """The controller missed the start of the window. Nothing was measured."""


def p99(values):
    return sorted(values)[math.ceil(len(values) * .99) - 1]


def wait_until(when, spin=0):
    """Sleep, but not in the last `spin` nanoseconds."""
    delay = when - spin - time.monotonic_ns()
    if delay > 0:
        time.sleep(delay / 1e9)
    while time.monotonic_ns() < when:
        pass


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


def fixture(shape):
    host = b'Host: localhost\r\n'
    if shape == 'post1k':
        return b'POST /in HTTP/1.1\r\n' + host + b'Content-Length: 1024\r\n\r\n' + b'u' * 1024, b''
    if shape == 'reply1k':
        return b'GET /out HTTP/1.1\r\n' + host + b'\r\n', b'd' * 1024
    if shape == 'text1':
        return b'GET /text HTTP/1.1\r\n' + host + b'\r\n', b'Hello from Ritsu\n'
    fields = b''.join(f'X-{i:02d}: abcdefghijklmnop\r\n'.encode() for i in range(1, int(shape[3:])))
    return b'GET / HTTP/1.1\r\n' + host + fields + b'\r\n', b''


def read_reply(reader, body, length_line, content_type=None):
    if reader.readline(4097) != b'HTTP/1.1 200 OK\r\n':
        raise ValueError('wrong status or truncated response')
    if content_type is None:
        a, b, end = (reader.readline(4097).lower() for _ in range(3))
        date = b if a == length_line else a if b == length_line else b''
    else:
        fields = [reader.readline(4097).lower() for _ in range(3)]
        if length_line not in fields or content_type not in fields:
            raise ValueError(f'wrong response fields: {fields!r}')
        date = next(field for field in fields if field not in (length_line, content_type))
        end = reader.readline(4097)
    if len(date) != 37 or not date.startswith(b'date: ') or not date.endswith(b' gmt\r\n') or end != b'\r\n':
        raise ValueError(f'wrong Date or header end: {date!r}, {end!r}')
    if body and reader.read(len(body)) != body:
        raise ValueError('wrong response body')


def peer(port, case, smoke):
    shape, mode = case.split('-')
    request, body = fixture(shape)
    length_line = f'content-length: {len(body)}\r\n'.encode()
    content_type = TEXT_TYPE if shape == 'text1' else None
    paced = mode == 'paced'
    depth = DEPTH[mode]
    with socket.create_connection(('127.0.0.1', port), timeout=10) as sock, sock.makefile('rb') as reader:
        sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        batch = request * depth
        for _ in range(2):
            sock.sendall(batch)
            for _ in range(depth):
                read_reply(reader, body, length_line, content_type)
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
            due = start + INTERVAL * turn if paced else now
            if due >= end or now >= end:
                break
            wait_until(due, INTERVAL // 20 if paced else 0)
            # A late reply delays the next launch too. That is latency, not lag of the peer.
            launches.append(time.monotonic_ns() - max(due, now))
            sock.sendall(batch)
            for _ in range(depth):
                read_reply(reader, body, length_line, content_type)
                latencies.append(time.monotonic_ns() - due)
        wait_until(end)
        print(len(latencies), time.monotonic_ns(), time.process_time_ns() - cpu,
              p99(latencies), max(1, p99(launches)), flush=True)


def sample(bins, arm, case, cpus, smoke, h2=False):
    if h2:
        server_args = ('cost-server', 'native')
        peer_command = (bins['candidate'], 'cost-peer')
    else:
        server_args = (os.getenv('H1_SERVER') or 'ritsu',)  # serve: the listener, not one connection
        peer_command = (sys.executable, '-B', __file__, 'peer')
    with ExitStack() as stack:
        # One CPU, so that the peers have more than the server can use. The second one, on x64
        # the other thread of the same core, stays idle.
        server = start_process(stack, str(cpus[0]), bins[arm], *server_args)
        tag, pid, port = announcement(server).split(',')
        if tag != 'listen' or int(pid) != server.pid:
            raise ValueError('wrong server announcement')
        mode = [('smoke' if smoke else 'screen')] if h2 else (['--smoke'] if smoke else [])
        peers = [start_process(stack, str(cpu), *peer_command, port, case, *mode) for cpu in cpus[2:]]
        if any(announcement(p) != 'ready' for p in peers):
            raise ValueError('peer did not verify warmup')
        if smoke:
            if any(p.wait(timeout=15) for p in peers) or server.poll() is not None:
                raise ValueError('fixture exited unexpectedly')
            print(f'verified {arm}/{case}: two peers, two batches per peer', flush=True)
            return ()
        # Linux process-wide CPUCLOCK_SCHED, excluding both peer processes.
        clock = (~server.pid << 3) | 2
        start = time.monotonic_ns() + 100_000_000
        for p in peers:
            p.stdin.write(f'{start} {WINDOW} {INTERVAL}\n' if h2 else f'{start}\n')
            p.stdin.flush()
        wait_until(start - 5_000_000)
        before = time.clock_gettime_ns(clock)
        if time.monotonic_ns() > start:
            raise LateStart
        rows = [list(map(int, p.communicate(timeout=WINDOW / 1e9 + 15)[0].split())) for p in peers]
        cpu = time.clock_gettime_ns(clock) - before
        if server.poll() is not None or any(p.returncode for p in peers):
            raise ValueError('server or peer exited early')
        counts, ends, peer_cpu, latency, launch = zip(*rows, strict=True)
        elapsed = max(ends) - start
        if min(ends) - start < WINDOW or elapsed > WINDOW * 1.05:
            raise ValueError('invalid measurement window')
        return (sum(counts), sum(counts) * 1e9 / elapsed, cpu / sum(counts), max(latency),
                max(c / (e - start) for c, e in zip(peer_cpu, ends)), max(launch))


def measure(args):
    if not args.smoke and os.getenv('GITHUB_ACTIONS') != 'true':
        raise ValueError('measurements run only on GitHub Actions')
    cpus = sorted(os.sched_getaffinity(0))[:4]
    if len(cpus) != 4:
        raise ValueError('need a server CPU, an idle one and two peer CPUs')
    bins = {arm: getattr(args, arm).resolve() for arm in ARMS}
    output = csv.writer(sys.stdout)
    if not args.smoke:
        output.writerow(FIELDS)
    for case, turn in itertools.product(args.cases, range(1 if args.smoke else ROUNDS)):
        if args.host > hosts(case):
            continue
        offset = turn // 2 % len(ARMS)
        for arm in (ARMS[offset:] + ARMS[:offset])[::-1 if turn % 2 else 1]:
            try:
                row = sample(bins, arm, case, cpus, args.smoke, args.h2)
            except LateStart:
                # The judge drops the round. The host goes on.
                print(f'late start, no sample: {case}/{turn}/{arm}', file=sys.stderr)
                continue
            if row:
                output.writerow((platform.machine(), args.host, case, turn, arm, *row))
                sys.stdout.flush()


def over_limit(case, arm, row):
    """Whether the peer or the host, not this arm, may have set the result."""
    return row['peer_cpu_fraction'] >= .80 or case.endswith('-paced') and (
        row['launch_p99_ns'] > 500_000
        or arm.startswith('present') and not 1940 <= row['requests_s'] <= 2060)


def load(paths, cases):
    """Samples by cell, round and arm. The same host number in a later file is a new host."""
    rows, contents, runs = {}, set(), Counter()
    rounds = tuple(map(str, range(ROUNDS)))
    for path in paths:
        text = path.read_text()
        if text in contents and text.count('\n') > 1:  # A host without a cell to measure writes only the header.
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


def effects(rows):
    """The log ratio of both candidate builds to both control builds, and of the second control to the first, by host."""
    found = {}
    for cell in sorted({key[:3] for key in rows}):
        bad = {arm: {rnd for rnd in map(str, range(ROUNDS)) if (*cell, rnd, arm) not in rows
                     or over_limit(cell[2], arm, rows[*cell, rnd, arm])} for arm in ARMS}
        left = sorted(set(map(str, range(ROUNDS))).difference(*bad.values()))
        if len(left) < ROUNDS:
            print('/'.join(cell), f'{len(left)} of {ROUNDS} rounds valid, over the peer limit or missing:',
                  ' '.join(f'{arm}={len(lost)}' for arm, lost in bad.items() if lost))
        if len(left) < VALID_ROUNDS:
            continue
        for metric in METRICS:
            p, c, p2, c2 = (math.log(statistics.median(rows[*cell, rnd, arm][metric] for rnd in left)) for arm in ARMS)
            found[*cell, metric] = (c + c2 - p - p2) / 2, p2 - p
    return found


def decide(case, metric, values):
    """pass, miss or undecided for one cell, from the log effects of the hosts by architecture."""
    lo, hi = METRICS[metric]
    # Turn every metric so that more is worse.
    sign, limit = (-1, -math.log(lo)) if metric == 'requests_s' else (1, math.log(hi))
    capped = not (metric == 'p99_ns' and case.endswith('-paced'))
    worse = [[sign * x for x in values[arch]] for arch in ARCHES]
    # A failure of a few hosts to measure must not hide a loss, so the misses come first.
    if any(found and (statistics.median(found) > limit or capped and max(found) > math.log(HOST_CAP))
           for found in worse):
        return 'miss'
    return 'pass' if all(len(found) >= .9 * hosts(case) for found in worse) else 'undecided'


def book_decide(case, metric, pairs, cpu_control):
    if not pairs or not .99 <= cpu_control <= 1.01:
        return 'undecided'
    limit = {'cpu_ns_request': 1.01, 'p99_ns': 1.05}[metric]
    if statistics.median(math.exp(x) for x, _ in pairs) > limit:
        return 'miss'
    return 'pass' if len(pairs) >= .9 * hosts(case) else 'undecided'


def judge(paths, cases=CASES, *, book=False):
    """0 if every cell passes, 1 if one fails, else 2. See docs/http2-measure.md and docs/one-server.md."""
    found = effects(load(paths, cases))
    outcome = {'pass': [], 'miss': [], 'undecided': []}
    metrics = ('cpu_ns_request', 'p99_ns') if book else METRICS
    cpu_control = {}
    for case, metric in itertools.product(cases, metrics):
        cell = {arch: [x for key, x in sorted(found.items()) if (key[0], *key[2:]) == (arch, case, metric)]
                for arch in ARCHES}
        if not book:
            result = decide(case, metric, {arch: [x for x, _ in pairs] for arch, pairs in cell.items()})
            outcome[result].append((case, metric))
        for arch, pairs in cell.items():
            if book:
                key = case, arch
                if metric == 'cpu_ns_request' and pairs:
                    cpu_control[key] = statistics.median(math.exp(control) for _, control in pairs)
                result = book_decide(case, metric, pairs, cpu_control.get(key, 1))
                outcome[result].append((case, metric))
            if pairs:
                ratios, control = ([math.exp(x) for x in side] for side in zip(*pairs))
                print(f'{result}: {case} {metric} {arch}, {len(pairs)} hosts, candidate/present '
                      f'{statistics.median(ratios):.3f} ({min(ratios):.3f} to {max(ratios):.3f}), present2/present '
                      f'{statistics.median(control):.3f} ({min(control):.3f} to {max(control):.3f})')
            else:
                print(f'{result}: {case} {metric} {arch}, no host')
    print('verdict:', ', '.join(f'{len(cells)} {name}' for name, cells in outcome.items()))
    if outcome['undecided']:
        print('repeat:', ','.join(dict.fromkeys(case for case, _ in outcome['undecided'])))
    return 1 if outcome['miss'] else 2 if outcome['undecided'] else 0


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    commands = cli.add_subparsers(dest='command', required=True)
    m = commands.add_parser('measure')
    for arm in ARMS:
        m.add_argument(arm, type=Path)
    m.add_argument('host', type=int, choices=range(1, max(HOSTS.values()) + 1))
    m.add_argument('--smoke', action='store_true')
    m.add_argument('--h2', action='store_true')
    p = commands.add_parser('peer')
    p.add_argument('port', type=int)
    p.add_argument('case', choices=CASES)
    p.add_argument('--smoke', action='store_true')
    j = commands.add_parser('judge')
    j.add_argument('samples', type=Path, nargs='+')
    j.add_argument('--h2', action='store_true')
    j.add_argument('--handler-book', action='store_true')
    for command in (m, j):
        command.add_argument('--cases', default='', help='only these, separated by commas')
    args = cli.parse_args()
    if args.command != 'peer':
        known = H2_CASES if args.h2 else CASES
        chosen = args.cases.split(',') if args.cases else known
        if not set(chosen) <= set(known):
            cli.error(f'the cases are {",".join(known)}')
        args.cases = tuple(case for case in known if case in chosen)
    if args.command == 'measure':
        measure(args)
    elif args.command == 'peer':
        peer(args.port, args.case, args.smoke)
    else:
        try:
            return judge(args.samples, args.cases, book=args.handler_book)
        except (ValueError, OSError, KeyError, TypeError) as error:
            print(f'no verdict: {error}', file=sys.stderr)
            return 2
    return 0


if __name__ == '__main__':
    sys.exit(main())
