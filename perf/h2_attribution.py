"""Diagnostic counts and interventions for the public HTTP upload and TLS heap."""
import argparse
from collections import Counter
from contextlib import ExitStack
import itertools
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import tempfile
import time

from h2 import barrier, delta, process, timeout
from h2_count import exclusive
from h2_profile import Profile

ARMS = ('h1', 'h2', 'compat', 'tokio')
MIB = 1 << 20


READ = ('read(', 'readv(', 'recvfrom(', 'recvmsg(')
WRITE = ('write(', 'writev(', 'sendto(', 'sendmsg(')
PREFACE = b'PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n'


def endpoint(paths, port, capture):
    """Per-thread strace -xx -yy; concatenate only successful socket prefixes."""
    outcomes = Counter()
    wire = {'in': bytearray(), 'out': bytearray()}
    threads = set()
    for path in paths:
        with path.open() as f:
            for line in f:
                if f':{port}->' not in line or not line.startswith((*READ, *WRITE)):
                    continue
                read = line.startswith(READ)
                raw = line.rsplit(' = ', 1)[-1].split()
                n = int(raw[0])
                if read:
                    outcomes[raw[1] if n < 0 else n] += 1
                if n > 0 and capture:
                    threads.add(path)
                    encoded = ''.join(re.findall(r'"((?:\\x[0-9a-f]{2})*)"', line))
                    payload = bytes.fromhex(encoded.replace('\\x', ''))
                    if len(payload) < n:
                        raise ValueError('socket trace truncated a successful call')
                    wire['in' if read else 'out'].extend(payload[:n])
    if capture and len(threads) != 1:
        raise ValueError('cannot establish a single connection driver I/O order')
    n = sum(count for size, count in outcomes.items() if isinstance(size, int) and size > 0)
    if not n:
        raise ValueError('no completed socket reads')
    return (dict(calls=outcomes.total(), positive=n,
                 positive_bytes=sum(size * count for size, count in outcomes.items() if isinstance(size, int)),
                 sizes=outcomes), wire)


def frames(wire, n):
    counts, grants = Counter(), Counter()
    if not wire['in'].startswith(PREFACE):
        raise ValueError('missing prior-knowledge preface')
    for side, raw in wire.items():
        cursor = len(PREFACE) if side == 'in' else 0
        while cursor < len(raw):
            header = raw[cursor:cursor + 9]
            if len(header) != 9:
                raise ValueError('partial H2 frame header')
            size = int.from_bytes(header[:3], 'big')
            kind = header[3]
            end = cursor + 9 + size
            if end > len(raw):
                raise ValueError('partial H2 frame payload')
            counts[side, kind, size] += 1
            if kind == 8:
                grants[side, 'connection' if header[5:] == b'\0' * 4 else 'stream'] += int.from_bytes(raw[cursor + 9:end], 'big') & 0x7fffffff
            cursor = end
    observed = sum(size * count for (side, kind, size), count in counts.items() if side == 'in' and kind == 0)
    if observed != n * MIB:
        raise ValueError(f'expected {n * MIB} DATA bytes, captured {observed}')
    return {'frames_by_direction_type_size': sorted((*k, v) for k, v in counts.items()),
            'grant_bytes': sorted((*k, v) for k, v in grants.items())}


def points(path):
    run = json.loads(path.read_text())
    result = {}
    for point in run['pps']:
        site = tuple(re.sub(r'^0x[0-9a-fA-F]+:\s*', '', run['ftbl'][frame]) for frame in point['fs'])
        # Merge only identical symbolized stacks, disregarding executable addresses.
        totals = result.setdefault(site, Counter())
        for key in ('tb', 'tbk', 'eb', 'ebk'):
            totals[key] += point.get(key, 0)
    return result


def attributes(a, b, bytes_key, blocks_key, count):
    rows = []
    for site in a.keys() | b.keys():
        size = (b.get(site, {}).get(bytes_key, 0) - a.get(site, {}).get(bytes_key, 0)) / count
        blocks = (b.get(site, {}).get(blocks_key, 0) - a.get(site, {}).get(blocks_key, 0)) / count
        if size or blocks:
            rows.append(dict(bytes=size, blocks=blocks, avg_size=size / blocks if blocks else None, stack=site))
    return sorted(rows, key=lambda r: abs(r['bytes']), reverse=True)


def replay(binary, arm, n, folder, mode='', *, profile=None, plateau=None, short=False, copy=False):
    cert = folder / 'cert.der' if plateau else '-'
    path = folder / 'dhat.json'
    trace = folder / 'read'
    h1 = arm == 'h1'
    prefix = []
    if mode == 'wire':
        calls = 'read,readv,recvmsg,recvfrom' + ('' if h1 else ',write,writev,sendto,sendmsg')
        prefix = ['strace', '--kill-on-exit', '-ff', '-v', '-xx', '-yy', '-s', '65536' if not h1 else '0',
                  '-o', trace, '-e', f'trace={calls}']
    elif mode.startswith('dhat'):
        prefix = ['valgrind', '-q', '--tool=dhat', '--num-callers=16', f'--mode={mode.split("-")[1]}',
                  f'--dhat-out-file={path}']
    elif mode == 'ir':
        path = folder / 'callgrind.out'
        prefix = ['valgrind', '-q', '--tool=callgrind', '--compress-strings=no', '--compress-pos=no',
                  f'--callgrind-out-file={path}']
    env = dict(os.environ)
    if copy:
        env['H2_GATE_ADD_COPY'] = '1'
    peer_env = dict(os.environ)
    if short:
        peer_env['H2_GATE_SHORT_UPLOAD'] = '1'
    command = [*prefix, binary, 'server', arm, cert, '1']
    with process(command[0], '0', *command[1:], env=env) as server:
        port = int(server.stdout.readline())
        case = ['memory', '32', '16', '1'] if plateau else ['upload', '1', '1', str(n)]
        peer_cpus, workers = ('2', '1') if plateau else ('2,3', '2')
        with process(binary, peer_cpus, 'client', 'h1' if h1 else 'h2', str(port), cert, *case, '0', workers, env=peer_env) as client:
            if plateau:
                for label in ('empty', 'idle', 'held', 'drained'):
                    if client.stdout.readline().strip() != label:
                        raise RuntimeError('missing heap plateau ' + label)
                    if label == plateau:
                        time.sleep(.18)
                        break
                    print('go', file=client.stdin, flush=True)
                server.terminate()
                if server.wait(timeout=20) != -signal.SIGTERM:
                    raise RuntimeError('DHAT did not finish at the requested plateau')
            else:
                instrumented = bool(mode)
                before = barrier(client, 'ready', server, instrumented, profile)
                after = barrier(client, 'done', server, instrumented, profile)
                observed, ns, _, p99, _, _ = map(int, client.stdout.readline().split(','))
                if observed != n or client.wait() or server.poll() is not None:
                    raise RuntimeError(f'upload incomplete: {observed}/{n}')
                if not instrumented:
                    cpu, _, _, _ = delta(after[0], before[0])
                    _, _, _, peer = delta(after[1], before[1])
                    row = dict(cpu_us_mib=cpu * 1e6 / n, p99_us=p99 / 1000, mib_s=n * 1e9 / ns,
                               peer_cpu=peer * 1e9 / ns)
                if mode.startswith('dhat') or mode == 'ir':
                    server.terminate()
                    if server.wait(timeout=20) != -signal.SIGTERM:
                        raise RuntimeError(f'{mode} did not finish')
    if mode == 'wire':
        reads, wire = endpoint(folder.glob('read.*'), port, capture=not h1)
        report = {'reads': reads}
        if not h1:
            report.update(frames(wire, n))
        return report
    if mode.startswith('dhat'):
        return points(path)
    if mode == 'ir':
        with path.open() as f:
            return exclusive(f)
    return row


def gather(args):
    binary = args.binary.resolve()
    args.output.mkdir(parents=True, exist_ok=True)
    signal.signal(signal.SIGALRM, timeout)

    def one(arm, n, mode='', **kwargs):
        signal.alarm(120)
        try:
            with tempfile.TemporaryDirectory() as tmp:
                return replay(kwargs.pop('binary', binary), arm, n, Path(tmp), mode, **kwargs)
        finally:
            signal.alarm(0)

    failures = []
    with args.output.joinpath('counts.jsonl').open('w') as out:
        def save(**row):
            print(json.dumps(row), file=out, flush=True)

        cases = [('h1', 'h1', {}), ('h2', 'h2', {}), ('compat', 'compat', {}), ('tokio', 'tokio', {}),
                 ('short', 'h2', {'short': True}), ('copy', 'h2', {'copy': True})]
        if args.credit:
            cases.append(('credit', 'h2', {'binary': args.credit.resolve()}))
        def observe(label, mode, work, **meta):
            try:
                save(variant=label, mode=mode, **meta, **work())
            except (ValueError, OSError, RuntimeError, subprocess.SubprocessError) as e:
                failures.append((label, mode))
                save(variant=label, mode=mode, **meta, error=repr(e))

        for label, arm, variant in cases:
            observe(label, 'wire', lambda: one(arm, 16, 'wire', **variant), n=16)
        timing = [*cases, ('h2-again', 'h2', {})]
        for round in range(7):
            rotated = timing[round:] + timing[:round]
            for label, arm, variant in reversed(rotated) if round % 2 else rotated:
                observe(label, 'time', lambda: one(arm, 128, **variant), round=round)
        if args.upload_only:
            if failures:
                raise SystemExit(f'missing upload observations (retaining partial artifacts): {failures}')
            return

        def upload_sites(arm, mode):
            a, b = (one(arm, n, 'dhat-' + mode) for n in (16, 32))
            return {'sites': attributes(a, b, 'tb', 'tbk', 16)}

        def instructions(arm):
            a, b = (one(arm, n, 'ir') for n in (16, 32))
            diff = Counter({name: (b[name] - a[name]) / 16 for name in a.keys() | b.keys()})
            return {'ir_per_mib': diff.total(), 'leaves': diff.most_common(40)}

        for arm, mode in itertools.product(ARMS, ('heap', 'copy')):
            observe(arm, 'upload-' + mode, lambda: upload_sites(arm, mode))
        for arm in ARMS:
            observe(arm, 'upload-ir', lambda: instructions(arm))
        for arm in ARMS[1:]:
            points_at = {}
            for label in ('empty', 'idle', 'held', 'drained'):
                try:
                    points_at[label] = one(arm, 0, 'dhat-heap', plateau=label)
                except (ValueError, OSError, RuntimeError, subprocess.SubprocessError) as e:
                    save(variant=arm, mode='heap-' + label, error=repr(e))
                    failures.append((arm, 'heap-' + label))
            for label, lo, hi, count in [('idle', 'empty', 'idle', 32), ('stream', 'idle', 'held', 512),
                                         ('retained', 'idle', 'drained', 32)]:
                if lo in points_at and hi in points_at:
                    save(variant=arm, mode=label, sites=attributes(points_at[lo], points_at[hi], 'eb', 'ebk', count))
    # Instrument overlapping concerns in separate processes. Never use profiled
    # times as the paired outcome. Save each arm even if a host lacks perf.
    if args.profile:
        for arm in ARMS:
            with args.output.joinpath(f'profile-{arm}.txt').open('w') as out, ExitStack() as stack:
                from contextlib import redirect_stdout
                stack.enter_context(redirect_stdout(out))
                tmp = stack.enter_context(tempfile.TemporaryDirectory())
                profile = Profile(Path(tmp), stack)
                n = 2048
                try:
                    row = one(arm, n, profile=profile)
                    profile.report(n, row['cpu_us_mib'])
                except (ValueError, OSError, RuntimeError, subprocess.SubprocessError) as e:
                    print('profile unavailable:', repr(e))
    if failures:
        raise SystemExit(f'missing diagnostic observations (retaining partial artifacts): {failures}')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('binary', type=Path)
    parser.add_argument('output', type=Path)
    parser.add_argument('--credit', type=Path)
    parser.add_argument('--profile', action='store_true')
    parser.add_argument('--upload-only', action='store_true', help='retry wire counters and paired upload timings only')
    gather(parser.parse_args())


if __name__ == '__main__':
    main()
