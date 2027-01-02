"""One free ARM64 rejection screen of one active worker. Patch only a disposable moving base."""
import argparse
from contextlib import ExitStack
import hashlib
import json
import os
from pathlib import Path
import shutil
import statistics
import subprocess
from tempfile import TemporaryDirectory

import baseline as b
from defaults import Child, Failure
from protocells import archive
from replacement_judge import load_ok, small_load_ok
from swap_checks import help_sample, quota_command
from tokio_attribution import snapshot
from tokio_sites import CARGO

BASE = '853ea3285fe590f1c04479c23616156f1425bf002c2b5080ffb69e0c7724648f'
MOVING = ('moving', 'trial')
ARMS = {'present': ('stock', 'ritsu'), 'tokio': ('stock', 'tokio'),
        'moving': ('moving', 'proto'), 'trial': ('trial', 'proto')}
CELLS = ('burst-5000-64', 'burst-5000', 'single-5000', 'closed-1000-64')
CASES = [c for name in CELLS for c in b.EVERY if c[0] == name]
MS = 10000


def build(tree, check):
    archive(b.ROOT.parent, BASE, tree)
    core = tree / 'crates/ritsu-core-proto'
    home = tree / 'perf/baseline'
    b.RELEASE = home / 'target/release'
    shutil.copyfile(b.ROOT / 'multicore/client.rs', tree / 'perf/multicore/client.rs')
    subprocess.run(['git', 'apply', b.ROOT / 'active-stall.patch'], cwd=tree, check=True)
    test = [*CARGO, 'test', '--locked', '-p', 'ritsu-core-proto', '--features', 'replacement-candidate']
    sources = {}
    for arm in ('stock', *MOVING):
        if arm == 'trial':
            subprocess.run(['git', 'apply', b.ROOT / 'active-workers.patch'], cwd=tree, check=True)
            shutil.copyfile(b.ROOT / 'active_shuttle.rs', core / 'tests/active.rs')
            with (core / 'tests/offer_shuttle.rs').open('a') as source:
                source.write('\nmod active;\n')
            subprocess.run([*test, '--test', 'offer_shuttle', '--', 'active::', '--test-threads=1'],
                           cwd=tree, check=True)
            subprocess.run([*test, '--test', 'blocking_wakers', '--test', 'runtime', '--test', 'shutdown',
                            '--test', 'lookout', '--', '--test-threads=1'], cwd=tree, check=True)
        sources[arm] = hashlib.sha256((core / 'src/runtime.rs').read_bytes()).hexdigest()
        opts = ['--bin', 'multicore_client'] if arm == 'stock' else ['--features', 'proto-candidate']
        subprocess.run([*CARGO, 'check' if check else 'build', '--release', '--locked', '--bin', 'server',
                        '--bin', 'probe', *opts], cwd=home, check=True)
        if not check:
            for name in ('server', 'probe', *(('multicore_client',) if arm == 'stock' else ())):
                shutil.copy2(b.RELEASE / name, tree / f'{name}-{arm}')
    return sources


def window(tree, cpus, group, arm, case):
    _, conns, payload, load, mode = case
    binary, runtime = ARMS[arm]
    server = Child(cpus[0], *quota_command([tree / f'server-{binary}', runtime, 2, payload, mode], group))
    pid = server.process.pid
    with ExitStack() as stack:
        stack.callback(server.close)
        address, _ = server.expect('listening')
        client = Child(cpus[1], tree / 'multicore_client-stock', address[0], conns, payload, load.removeprefix('='),
                       500, MS, 2 if load == 'closed' else 1)
        stack.callback(client.close)
        client.expect('connected')
        server.send('noise')
        client.send('go')
        client.expect('begin')
        before = snapshot(pid, group)
        client.expect('end')
        after = snapshot(pid, group)
        _, lines = client.expect('done')
        server.send('quit')
        if server.process.wait(timeout=5):
            raise Failure('bad server exit')
    v = {line[0]: line[1:] for line in lines}
    n = int(v['replies'][0])
    row = dict(replies=n, per_second=n * 1000 / MS, sent=int(v['arrivals'][0]), near=float(v['arrivals'][1]),
               latency_samples=int(v['latency'][0]), p99_us=float(v['latency'][2]), max_us=float(v['latency'][4]),
               client_lag_us=float(v['lag'][3]), client_busy=[float(x) for x in v['busy']], isolated=True)
    row.update({k: after[k] - before[k] for k in before})
    if load == 'closed':
        row['valid'] = load_ok(row, spinning=True, paced=False)
    else:
        row['valid'] = (n == row['sent'] == row['latency_samples'] == MS * 5
                        and small_load_ok(row, 'burst' in load))
    return row


def nearest(values, q):
    return sorted(values)[max(0, -int(-q * len(values) // 1) - 1)]


def screen(tree, out, group, sources):
    cpus = b.processors()
    assert len(b.physical_cpus(cpus[0])) == 2 and cpus[1]
    assert b.physical_cpus(cpus[0]).isdisjoint(b.physical_cpus(cpus[1]))
    assert (group / 'cpu.max').read_text().split()[0] == 'max'
    (out / 'receipt.json').write_text(json.dumps(dict(base=BASE, sources=sources, cpus=cpus)))
    arms = list(ARMS)
    with (out / 'samples.jsonl').open('w', buffering=1) as log:
        def record(**row):
            log.write(json.dumps(row) + '\n')

        for n in range(10):
            order = arms[n % 4:] + arms[:n % 4]
            if n // 4 % 2:
                order.reverse()
            for case in CASES if n % 2 == 0 else CASES[::-1]:
                for arm in order:
                    try:
                        row = window(tree, cpus, group, arm, case)
                    except (Failure, OSError, subprocess.SubprocessError) as error:
                        row = dict(valid=False, failure=str(error))
                    record(tool='time', n=n, case=case[0], arm=arm, **row)
            print('round', n, flush=True)
        for n in range(3):
            for arm in arms[n:] + arms[:n]:
                binary, runtime = ARMS[arm]
                cmd = [tree / f'probe-{binary}', runtime]
                a, z = (b.traced(runtime, 'sleep', count, probe=cmd, cpus=cpus[0]) for count in (500, 1000))
                record(tool='sleep', n=n, arm=arm, small=a, large=z, slope=(sum(z.values()) - sum(a.values())) / 500)
        for mode, cores in [('two', cpus[0]), ('one', cpus[0][:1]), ('half', cpus[0][:1])]:
            quota = group if mode == 'half' else None
            if quota:
                subprocess.run(['sudo', 'tee', group / 'cpu.max'], input=b'50000 100000\n', check=True)
            for arm in arms:
                binary, runtime = ARMS[arm]
                cmd = [tree / f'probe-{binary}', runtime]
                plant = ['env', 'PROTO_WATCH_US=0', *cmd] if arm in MOVING else None
                row = help_sample(cmd, plant, cores, 2, b.HELP_BLOCKS, out / f'help-{mode}-{arm}.txt', quota)
                record(tool='help', mode=mode, arm=arm, **row)
        subprocess.run(['sudo', 'tee', group / 'cpu.max'], input=b'max 100000\n', check=True)
        for arm in arms:
            binary, runtime = ARMS[arm]
            text = subprocess.run(['taskset', '-c', ','.join(map(str, cpus[0])), tree / f'probe-{binary}', runtime,
                                   'stall', '100', '2'], check=True, text=True, stdout=subprocess.PIPE,
                                  timeout=600).stdout
            (out / f'stall-{arm}.txt').write_text(text)
            rows = [line.split() for line in text.splitlines()]
            for kind in ('isolated', 'series'):
                waits = [int(ns) / 1000 for name, ns in rows if name == kind]
                record(tool='stall', arm=arm, kind=kind, blocks=len(waits), p50_us=statistics.median(waits),
                       p99_us=nearest(waits, .99), max_us=max(waits))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--out', type=Path)
    parser.add_argument('--group', type=Path)
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    if not args.check and not (args.group and args.out and b.ARM and b.LINUX and os.getenv('GITHUB_ACTIONS') == 'true'):
        parser.error('requires hosted ARM64 Linux')
    os.environ.update(CARGO_BUILD_JOBS='4', PROTO_CANDIDATE_LAYOUT='shared', RITSU_TEST_CANDIDATE_LAYOUT='shared',
                      LC_ALL='C')
    assert len(CASES) == len(CELLS)
    with TemporaryDirectory() as tmp:
        tree = Path(tmp).resolve()
        sources = build(tree, args.check)
        if not args.check:
            screen(tree, args.out.resolve(), args.group, sources)
