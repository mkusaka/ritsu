"""Hosted matched HTTP/1.1 caller-buffer screen; see docs/h1-direct-body.md."""
import argparse
from contextlib import ExitStack
import itertools
import json
import os
from pathlib import Path
import re
import shutil
import socket
import statistics
import subprocess
import tempfile
import time

from gatecensus import os_counts, settle
import protocells as p

MIB = 1 << 20
CELLS = ('h1-direct', 'h1-direct-tls', 'h1-chunk', 'h1-chunk-tls')
ARMS = ('present', 'repeat', 'candidate', 'tokio')


def build(base, folder, target, census=False):
    source = folder / 'main'
    if not source.exists():
        source.mkdir()
        p.archive(p.ROOT, base, source)
        shutil.rmtree(source / 'perf/receive')
        shutil.copytree(p.ROOT / 'perf/receive', source / 'perf/receive', ignore=shutil.ignore_patterns('target'))
    result = {}
    for arm in ('present', 'candidate') if census else ('present', 'candidate', 'tokio'):
        root = p.ROOT if arm == 'candidate' else source
        command = ['cargo', '+1.101.0', 'build', '--locked', '--release', '--manifest-path',
                   root / 'perf/receive/Cargo.toml', '--target-dir', target, '--bin', 'protocells']
        subprocess.run(command + (['--features', 'census'] if census else []), check=True,
                       env={**os.environ, 'PROTOCELLS_ARM': arm})
        binary = folder / (arm + ('-census' if census else ''))
        shutil.copy2(target / 'release/protocells', binary)
        if subprocess.check_output([binary, 'arm'], text=True).strip() != arm:
            raise ValueError(f'wrong executable for {arm}')
        result[arm] = binary
    result['repeat'] = result['present']
    return result


def paired(rounds, metric):
    valid = [r for r in rounds if all(r[a]['valid'] for a in ARMS[:3])]
    if len(valid) < 4:
        return dict(rounds=len(valid), usable=False)
    ratios, spread = [], []
    for r in valid:
        a, b, c = (r[x][metric] for x in ARMS[:3])
        ratios.append(c / a)
        spread.append(max(a, b) / min(a, b))
    change, duplicate = statistics.median(ratios), statistics.median(spread)
    return dict(rounds=len(valid), ratio=change, duplicate=duplicate,
                usable=duplicate <= 1.05 and (change >= .95 or duplicate - 1 < 1 - change))


def instructions(binary, case, count, path):
    command = ['valgrind', '--tool=callgrind', '--error-exitcode=97', f'--callgrind-out-file={path}',
               binary, 'replay-h1', case, str(count)]
    if subprocess.check_output(command, text=True, timeout=120).strip() != str(count):
        raise ValueError('incomplete instruction replay')
    text = path.read_text()
    if not re.search(r'^events: Ir$', text, re.M):
        raise ValueError('missing instruction event')
    return int(re.search(r'^summary: (\d+)$', text, re.M)[1])


def upload(size):
    """The start of protocells' `payload(1, n)`; anything else is a rejected body."""
    return (1).to_bytes(8, 'big') + bytes([1 ^ 0x5a]) * (size - 8)


def slow_upload_memory_1000(binary, cpus, kind):
    cpu, _, workers = cpus
    protocol = 'h1' if kind == 'idle' else kind
    with p.process(binary, cpu, 'server', protocol, str(MIB), '64', '-', str(workers), '1000') as server:
        port = int(server.stdout.readline())
        proc = Path('/proc') / str(server.pid)
        empty = os_counts(proc)['sockets']
        peers, rows = [], []
        with ExitStack() as stack:
            for size in (0, 500, 1000):
                new = [stack.enter_context(socket.create_connection(('127.0.0.1', port), timeout=10))
                       for _ in range(size - len(peers))]
                peers.extend(new)
                if kind != 'idle':
                    framing = (b'Transfer-Encoding: chunked\r\n\r\n100000\r\n' if kind == 'h1-chunk'
                               else b'Content-Length: 1048576\r\n\r\n')
                    for sock in new:
                        sock.sendall(b'POST /1 HTTP/1.1\r\nHost: localhost\r\n' + framing + upload(96 << 10))
                    for _ in range(4):
                        for sock in new:
                            sock.sendall(upload(9)[-1:])
                        time.sleep(.075)
                    if size == 1000:
                        for _ in range(4):
                            for sock in peers:
                                sock.sendall(upload(9)[-1:])
                            time.sleep(.075)
                    until = time.monotonic() + 10
                    while True:
                        command = ['ss', '-tnH', 'state', 'established', f'( sport = :{port} )']
                        tcp = subprocess.check_output(command, text=True).splitlines()
                        if len(tcp) == size and all(line.split()[-4] == '0' for line in tcp):
                            break
                        if time.monotonic() >= until:
                            # A nonzero last number is a rejected or cut upload; stderr says which.
                            raise ValueError(f'incomplete slow-upload prefix; accepted, closed, replies, errors: {p.stats(server)}')
                        time.sleep(.025)
                time.sleep(.25)
                hold = settle(server, accepted=size, ready=size, closed=0, replies=0, errors=0)
                os_row = os_counts(proc)
                if os_row['sockets'] != empty + size:
                    raise ValueError('wrong held socket count')
                rows.append(dict(peers=size, **hold, **os_row))
            server.terminate()
            server.wait(timeout=10)
    return rows


def run(base, host, out, memory_only):
    tip = p.git(p.ROOT, 'rev-parse', 'HEAD')
    if p.revision(base)[1] != base:
        raise ValueError('use the full control commit')
    subprocess.run(['git', 'merge-base', '--is-ancestor', base, tip], check=True)
    out.mkdir(parents=True, exist_ok=True)
    cpus = p.placement(False)
    target = p.ROOT / 'target/h1-direct'
    target.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=target) as tmp, (out / 'samples.jsonl').open('w') as samples:
        folder = Path(tmp)

        def emit(kind, **row):
            print(json.dumps(dict(host=host, base=base, tip=tip, cpus=cpus, kind=kind, **row)),
                  file=samples, flush=True)

        if not memory_only:
            plain = build(base, folder, target)
            p.CELLS['direct-mib'] = (MIB, 64, 160)
            for cell in CELLS:
                rounds = []
                for i in range(5):
                    round_ = {}
                    shift = (host + i) % len(ARMS)
                    for arm in ARMS[shift:] + ARMS[:shift]:
                        row = p.sample(plain, arm, cell, 'direct-mib', 'closed', cpus, False, 1)
                        emit('native', protocol=cell, round=i, arm=arm, **row)
                        round_[arm] = row
                    rounds.append(round_)
                emit('paired', protocol=cell, cpu=paired(rounds, 'cpu_ns_per_request'), p99=paired(rounds, 'p99_ns'))

            for case in ('get', 'post', 'post-reader', 'small-chunk'):
                invocations = (256, 512)
                for arm, count in itertools.product(ARMS[:3], invocations):
                    path = out / f'{case}-{arm}-{count}.callgrind'
                    emit('instructions', case=case, arm=arm, requests=count,
                         instructions=instructions(plain[arm], case, count, path))

        census = build(base, folder, target, census=True)
        for kind, arm in itertools.product(('idle', 'h1-direct', 'h1-chunk'), ARMS[:3]):
            emit('memory', case=kind, arm=arm, rows=slow_upload_memory_1000(census[arm], cpus, kind))


def judge(folder):
    hosts = {}
    revisions = set()
    for path in folder.rglob('samples.jsonl'):
        rows = [json.loads(line) for line in path.read_text().splitlines()]
        if rows:
            hosts[path.parent.name] = rows
            revisions.update((r['base'], r['tip']) for r in rows)
    if len(revisions) != 1:
        raise ValueError('expected one base/candidate pair')
    for arch in ('x86-64', 'ARM64'):
        members = [rows for name, rows in sorted(hosts.items()) if ('-arm-' in name) == (arch == 'ARM64')]
        print(f'## {arch} ({len(members)}/6 hosts reported)')
        for protocol in CELLS:
            usable = [r for rows in members for r in rows if r['kind'] == 'paired' and r['protocol'] == protocol
                      and r['cpu']['usable'] and r['p99']['usable']]
            misses = sum(r['cpu']['ratio'] > .90 or r['p99']['ratio'] > 1.05 for r in usable)
            verdict = 'miss' if misses else 'pass' if len(usable) >= 3 else 'not decidable'
            print(f'- {protocol}: {verdict}, {len(usable)}/6 usable, {misses} outside')
        for kind, cases in [('instructions', ('get', 'post', 'post-reader', 'small-chunk')),
                            ('memory', ('idle', 'h1-direct', 'h1-chunk'))]:
            for case in cases:
                values = []
                for rows in members:
                    receipts = [r for r in rows if r['kind'] == kind and r['case'] == case]
                    if kind == 'instructions' and len(receipts) == 6:
                        sizes = {(r['arm'], r['requests']): r['instructions'] for r in receipts}
                        values.append([sizes[a, 512] - sizes[a, 256] for a in ARMS[:3]])
                    if kind == 'memory' and len(receipts) == 3:
                        held = {r['arm']: [v['heap_bytes'] for v in r['rows']] for r in receipts}
                        values.append([held[a][2] - held[a][1] for a in ARMS[:3]])
                usable = [(a, c) for a, b, c in values if a == b]
                misses = sum((a != c if kind == 'instructions' else c > a) for a, c in usable)
                verdict = 'miss' if misses else 'pass' if len(usable) >= 2 else 'not decidable'
                print(f'- {kind}/{case}: {verdict}, {len(usable)}/6 exact duplicate hosts; main / duplicate / candidate: {values}')


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('base', nargs='?')
    cli.add_argument('host', type=int, nargs='?')
    cli.add_argument('out', type=Path, nargs='?')
    cli.add_argument('--judge', type=Path)
    cli.add_argument('--memory-only', action='store_true', help='skip the timing and instruction cells')
    args = cli.parse_args()
    if args.judge:
        judge(args.judge)
    elif os.getenv('GITHUB_ACTIONS') != 'true' or not (args.base and args.host and args.out):
        cli.error('use hosted Linux, with a base, host and output')
    else:
        run(args.base, args.host, args.out.resolve(), args.memory_only)


if __name__ == '__main__':
    main()
