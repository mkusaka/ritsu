"""Paired retained-readiness screen. Rules: docs/readiness-loop.md."""
import argparse
from contextlib import nullcontext
import json
import math
import os
from pathlib import Path
import platform
import shutil
import socket
from statistics import median
import subprocess
import tempfile
import time

import baseline as base

ARMS = ('control', 'trial')
ARCHES = ('x86_64', 'aarch64')
ROUNDS = 5
HELP = 1000
TAILS = ('p50_us', 'p99_us', 'p999_us')
SERVICE = (*TAILS, 'cpu_us', 'per_second')
BASELINE = {case[0]: case for case in base.EVERY}
ECHO = {name: BASELINE[name] for name in (
    'closed-64-64', 'paced-64', 'even-paced', 'busy-worker', 'blocked-worker', 'one-worker-paced')}
CASES = (*ECHO, 'http-closed', 'http-paced', 'fresh', 'help')


def build(root):
    cargo = ('cargo', f'+{base.RUST}', 'build', '--release', '--locked', '--target-dir', root)
    base.run(*cargo, '--bin', 'defaults_client', cwd=base.ROOT)
    base.defaults.BIN = root / 'release'
    for arm in ARMS:
        features = ['--features', 'ritsu/retained-readiness'] if arm == 'trial' else []
        print(arm, features, flush=True)
        base.run(*cargo, '--bin', 'server', '--bin', 'probe', '--bin', 'relief', *features, cwd=base.HOME)
        (root / arm).mkdir()
        for binary in ('server', 'probe', 'relief'):
            shutil.copy2(root / 'release' / binary, root / arm)


def latency(ns):
    ns.sort()
    return {name: ns[int(len(ns) * q)] / 1000 for name, q in zip(TAILS, (.5, .99, .999))} if ns else {}


def serial(case, cpus):
    fresh = case == 'fresh'
    period = 500_000 if case == 'http-paced' else 0
    command = ['taskset', '-c', ','.join(map(str, cpus)), *base.program('probe', 'ritsu'),
               'accept' if fresh else 'http', '0']
    with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as server:
        host, port = server.stdout.readline().strip().split(':')
        address = host, int(port)
        with nullcontext() if fresh else socket.create_connection(address, timeout=2) as peer:
            if not fresh:
                peer.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
            for window in (base.WARM, base.WINDOW):
                samples = []
                cpu = base.cpu_time(server.pid)
                start = due = time.monotonic_ns()
                end = start + window * 1_000_000
                while (now := time.monotonic_ns()) < end:
                    if period:
                        if due >= end:
                            break
                        if now < due:
                            time.sleep((due - now) / 1e9)
                        now = due
                        due += period
                    if fresh:
                        with socket.create_connection(address, timeout=2) as conn:
                            conn.shutdown(socket.SHUT_WR)
                            if conn.recv(1):
                                raise ValueError('expected EOF')
                    else:
                        peer.sendall(base.REQUEST)
                        reply = b''
                        while not reply.endswith(b'\r\n\r\nhello'):
                            piece = peer.recv(4096)
                            if not piece or len(reply) > 8192:
                                raise ValueError('invalid HTTP reply')
                            reply += piece
                        if not reply.startswith(b'HTTP/1.1 200 '):
                            raise ValueError('unexpected status')
                    samples.append(time.monotonic_ns() - now)
                elapsed = time.monotonic_ns() - start
                used = base.cpu_time(server.pid) - cpu
    return latency(samples) | dict(cpu_us=used / len(samples) / 1000, per_second=len(samples) * 1e9 / elapsed)


def sample(case, cpus, count):
    if case in ECHO:
        return base.socket_sample(ECHO[case], 'ritsu', cpus)
    if case == 'help':
        lines = base.run('taskset', '-c', ','.join(map(str, cpus[0])), base.RELEASE / 'relief', count,
                         timeout=90).splitlines()
        return latency([int(v) for v in lines if v != 'timeout']) | dict(
            attempts=len(lines), timeouts=lines.count('timeout'))
    return serial(case, cpus[0])


def valid(case, row, count=HELP):
    if case == 'help' and (row.get('timeouts') != 0 or row.get('attempts') != count):
        return False
    return all(type(row.get(k)) in (int, float) and math.isfinite(row[k]) and row[k] > 0
               for k in (TAILS if case == 'help' else SERVICE)) and row['p50_us'] <= row['p99_us'] <= row['p999_us']


def measure(host, smoke):
    arch = platform.machine()
    if arch not in ARCHES:
        raise ValueError(arch)
    rounds, count = (2, 3) if smoke else (ROUNDS, HELP)
    if smoke:
        base.WARM, base.WINDOW, base.PACED_WINDOW = 50, 150, 150
    cpus = base.processors()
    print(arch, host, 'server/client CPUs', cpus, flush=True)
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        build(root)
        os.sched_setaffinity(0, cpus[1])
        with open(f'{arch}-{host}.jsonl', 'w') as out:
            for case in CASES:
                for pair in range(rounds):
                    for arm in ARMS if (host + pair) % 2 else reversed(ARMS):
                        base.RELEASE = root / arm
                        row = sample(case, cpus, count)
                        print(json.dumps([case, pair, arm, row], allow_nan=False), file=out, flush=True)
                        if smoke and not valid(case, row, count):
                            raise ValueError((case, arm))
                print(case, rounds, 'pairs', flush=True)


def verdict(root, arch):
    ratios = {}
    for host in base.HOSTS:
        files = list(root.rglob(f'{arch}-{host}.jsonl'))
        if len(files) != 1:
            return 'inconclusive: missing or duplicate host'
        rows = {}
        try:
            for line in files[0].read_text().splitlines():
                case, pair, arm, row = json.loads(line)
                key = case, pair, arm
                if (case not in CASES or type(pair) is not int or pair not in range(ROUNDS) or arm not in ARMS
                        or key in rows or not isinstance(row, dict) or not valid(case, row)):
                    return 'inconclusive: invalid sample or timeout'
                rows[key] = row
            for case in CASES:
                for metric in TAILS if case == 'help' else ('p99_us', 'cpu_us', 'per_second'):
                    values = [rows[case, i, 'trial'][metric] / rows[case, i, 'control'][metric] for i in range(ROUNDS)]
                    ratios.setdefault((case, metric), []).append(values)
        except (ValueError, KeyError, TypeError, OverflowError):
            return 'inconclusive: missing or malformed pair'
    gain = mixed = loss = False
    for (case, metric), hosts in ratios.items():
        medians = [median(h) for h in hosts]
        print(arch, case, metric, ' '.join(f'{v:.4f}' for v in medians))
        higher = metric == 'per_second'
        losses = [m < .97 if higher else m > 1.03 for m in medians]
        if any(losses):
            if all(losses) and all(sum(v < 1 if higher else v > 1 for v in h) >= 4 for h in hosts):
                loss = True
            else:
                mixed = True
        if case != 'help' and not higher and min(medians) <= .97:
            if max(medians) <= .97 and all(sum(v < 1 for v in h) >= 4 for h in hosts):
                gain = True
            else:
                mixed = True
    if loss:
        return 'loss'
    if mixed:
        return 'inconclusive: mixed'
    return 'win' if gain else 'inconclusive: no gain'


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(required=True, dest='command')
    run = commands.add_parser('measure')
    run.add_argument('host', type=int, choices=base.HOSTS)
    run.add_argument('--smoke', action='store_true')
    commands.add_parser('report').add_argument('root', type=Path)
    args = parser.parse_args()
    if args.command == 'measure':
        measure(args.host, args.smoke)
    else:
        for arch in ARCHES:
            print(f'**{arch}: {verdict(args.root, arch)}**')
