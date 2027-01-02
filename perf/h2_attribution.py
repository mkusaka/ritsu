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


def endpoint_reads(paths, port):
    """Per-thread strace -yy, successful bytes and unsuccessful socket reads.

    Don't count non-socket work or treat EAGAIN as a successful zero-byte read.
    """
    outcomes = Counter()
    for path in paths:
        for line in path.read_text().splitlines():
            if f':{port}->' not in line or not line.startswith(('read(', 'readv(', 'recvfrom(', 'recvmsg(')):
                continue
            raw = line.rsplit(' = ', 1)[-1]
            outcome = raw.split()[0]
            if outcome == '-1':
                outcomes[raw.split()[1]] += 1
            elif outcome.isdigit():
                outcomes[int(outcome)] += 1
            else:
                raise ValueError('unparseable read result: ' + line)
    n = sum(count for size, count in outcomes.items() if isinstance(size, int) and size > 0)
    if not n:
        raise ValueError('no completed socket reads')
    return dict(calls=outcomes.total(), positive=n,
                positive_bytes=sum(size * count for size, count in outcomes.items() if isinstance(size, int)),
                sizes=outcomes)


def frames(text, port):
    counts, grants = Counter(), Counter()

    def number(s):
        return int(s, 16) if s.startswith('0x') else int(s)
    for line in text.splitlines():
        src, types, sizes, streams, increments = line.split('\t')
        side = 'out' if int(src) == port else 'in'
        increments = iter(increments.split(',') if increments else ())
        for kind, size, stream in zip(types.split(','), sizes.split(','), streams.split(','), strict=True):
            kind = number(kind)
            counts[side, kind, number(size)] += 1
            if kind == 8:
                grants[side, 'connection' if number(stream) == 0 else 'stream'] += number(next(increments))
        if next(increments, None) is not None:
            raise ValueError('unmatched WINDOW_UPDATE increments')
    return counts, grants


def wire_report(path, port, n):
    text = subprocess.check_output(['tshark', '-n', '-r', path, '-d', f'tcp.port=={port},http2',
                                    '-Y', 'http2.type', '-T', 'fields', '-e', 'tcp.srcport',
                                    '-e', 'http2.type', '-e', 'http2.length', '-e', 'http2.streamid',
                                    '-e', 'http2.window_update.window_size_increment'], text=True)
    counts, grants = frames(text, port)
    if sum(size * count for (side, kind, size), count in counts.items() if side == 'in' and kind == 0) != n * MIB:
        raise ValueError('incomplete captured upload bytes')
    return {'frames_by_direction_type_size': sorted((*k, v) for k, v in counts.items()),
            'grant_bytes': sorted((*k, v) for k, v in grants.items())}


def capture(stack, path, port):
    err = stack.enter_context(path.with_suffix('.log').open('w+'))
    proc = stack.enter_context(subprocess.Popen(['sudo', '-n', 'tcpdump', '-i', 'lo', '-Z', 'root', '-B', '8192', '-s', '0',
                                                 '-U', '-w', path, 'tcp', 'port', str(port)], stderr=err))

    def finish():
        if proc.poll() is None:
            proc.send_signal(signal.SIGINT)
        if proc.wait(timeout=10):
            raise RuntimeError('tcpdump failed')
        err.seek(0)
        if not re.search(r'^0 packets dropped by kernel\b', err.read(), re.M):
            raise RuntimeError('wire capture lost packets')

    stack.callback(finish)
    for _ in range(200):
        err.seek(0)
        if 'listening on' in err.read():
            return
        if proc.poll() is not None:
            break
        time.sleep(.01)
    raise RuntimeError('tcpdump did not start')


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
    path = folder / ('wire.pcap' if mode == 'wire' else 'dhat.json')
    trace = folder / 'read'
    h1 = arm == 'h1'
    prefix = []
    if mode == 'wire':
        prefix = ['strace', '--kill-on-exit', '-ff', '-yy', '-s', '0', '-o', trace, '-e', 'trace=read,readv,recvmsg,recvfrom']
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
        with ExitStack() as tap:
            if mode == 'wire' and not h1:
                capture(tap, path, port)
            case = ['memory', '32', '16', '1'] if plateau else ['upload', '1', '1', str(n)]
            with process(binary, '2', 'client', 'h1' if h1 else 'h2', str(port), cert, *case, '0', '1', env=peer_env) as client:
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
                    observed, ns, _, tail, _, _ = map(int, client.stdout.readline().split(','))
                    if observed != n or client.wait() or server.poll() is not None:
                        raise RuntimeError(f'upload incomplete: {observed}/{n}')
                    if not instrumented:
                        cpu, _, _, _ = delta(after[0], before[0])
                        _, _, _, peer = delta(after[1], before[1])
                        row = dict(cpu_us_mib=cpu * 1e6 / n, p99_us=tail / 1000, mib_s=n * 1e9 / ns,
                                   peer_cpu=peer * 1e9 / ns)
                    if mode.startswith('dhat') or mode == 'ir':
                        server.terminate()
                        if server.wait(timeout=20) != -signal.SIGTERM:
                            raise RuntimeError(f'{mode} did not finish')
    if mode == 'wire':
        report = {'reads': endpoint_reads(folder.glob('read.*'), port)}
        if not h1:
            report.update(wire_report(path, port, n))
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
    gather(parser.parse_args())


if __name__ == '__main__':
    main()
