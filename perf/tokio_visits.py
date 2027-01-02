"""One free ARM64 rejection screen. Patch only disposable shared-core sources."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory

import atomic_sites
import baseline as b
from defaults import Failure
from help_cost import cut
from protocells import archive
from swap_checks import help_sample
import tokio_attribution as attribution
import tokio_gap as gap
from tokio_sites import CARGO, TARGET, instrument

BASE = '853ea3285fe590f1c04479c23616156f1425bf002c2b5080ffb69e0c7724648f'
MOVING = ('moving', 'b1', 'b2')
ARMS = {'present': ('stock', 'ritsu', 2), 'tokio': ('stock', 'tokio', 2),
        **{arm: (arm, 'proto', 2) for arm in MOVING}}
CASES = [c for c in b.EVERY if c[0] in ('burst-5000-64', 'burst-5000')]


def build(tree, out, check):
    archive(b.ROOT.parent, BASE, tree)
    core = tree / 'crates/ritsu-core-proto'
    tests = core / 'tests'
    shutil.copyfile(b.ROOT / 'visits_shuttle.rs', tests / 'visits.rs')
    with (tests / 'offer_shuttle.rs').open('a') as source:
        source.write('\nmod visits;\n')
    test = [*CARGO, 'test', '--locked', '-p', 'ritsu-core-proto', '--features', 'replacement-candidate']
    subprocess.run([*test, '--test', 'offer_shuttle', '--', 'visits::', '--test-threads=1', '--nocapture'],
                   cwd=tree, check=True)
    runtime = core / 'src/runtime.rs'
    home = tree / 'perf/baseline'
    client = tree / 'perf/multicore/client.rs'
    shutil.copyfile(b.ROOT / 'multicore/client.rs', client)
    cut(client, '    seen\n}', '    thread::sleep(Duration::from_millis(250));\n    seen\n}')
    b.RELEASE = home / 'target/release'
    sources = {}
    for arm in ('stock', *MOVING):
        if arm in ('b1', 'b2'):
            subprocess.run(['git', 'apply', b.ROOT / f'visits-{arm}.patch'], cwd=tree, check=True)
            subprocess.run([*test, '--test', 'blocking_wakers', '--test', 'runtime', '--test', 'shutdown',
                            '--test', 'lookout', '--', '--test-threads=1'], cwd=tree, check=True)
        sources[arm] = runtime.read_bytes()
        opts = ['--bin', 'multicore_client'] if arm == 'stock' else ['--features', 'proto-candidate', '--bin', 'probe']
        subprocess.run([*CARGO, 'check' if check else 'build', '--release', '--locked', '--bin', 'server', *opts],
                       cwd=home, check=True)
        if not check:
            for name in ('server', 'multicore_client' if arm == 'stock' else 'probe'):
                shutil.copy2(b.RELEASE / name, tree / f'{name}-{arm}')
    # Count only. Keep the sockets open until the stop command; no warm sends.
    shutil.copyfile(b.ROOT / 'multicore/client.rs', client)
    for arm in MOVING:
        runtime.write_bytes(sources[arm])
        marker = 'self.worker.movable.store(self.queue.movable(), Relaxed);'
        cut(runtime, marker, 'std::sync::atomic::count_site(20); ' + marker)
        if arm == 'moving':
            instrument(tree, out, check)
        else:
            atomic_sites.rebuild(tree, CARGO, TARGET, check)
        if not check:
            (tree / arm).mkdir()
            (tree / 'counted').rename(tree / arm / 'counted')
    return {k: hashlib.sha256(v).hexdigest() for k, v in sources.items()}


def screen(tree, out, group, hashes):
    cpus = b.processors()
    assert len(b.physical_cpus(cpus[0])) == 2 and cpus[1]
    assert b.physical_cpus(cpus[0]).isdisjoint(b.physical_cpus(cpus[1]))
    assert (group / 'cpu.max').read_text().split()[0] == 'max'
    (out / 'receipt.json').write_text(json.dumps(dict(base=BASE, sources=hashes, cpus=cpus)))
    with (out / 'samples.jsonl').open('w', buffering=1) as log:
        def record(**row):
            log.write(json.dumps(row) + '\n')

        for tool, rounds, required in [('sites', 3, 1), ('time', 10, 8)]:
            if tool == 'time':
                b.WARM = 500
                shutil.copy2(tree / 'multicore_client-stock', b.RELEASE / 'multicore_client')
            common = {case[1]: 0 for case in CASES}
            for n in range(rounds):
                arms = list(ARMS) if n % 2 == 0 else list(reversed(ARMS))
                first = n // 2
                for case in CASES if n % 2 == 0 else CASES[::-1]:
                    conns = case[1]
                    complete = True
                    for arm in arms[first:] + arms[:first]:
                        path = out / f'{tool}-{conns}-{arm}-{n}.txt'
                        try:
                            if tool == 'time':
                                row = attribution.window(tree, cpus, group, arm, conns, tool, path, arms=ARMS)
                            else:
                                binary = tree / (arm if arm in MOVING else 'moving')
                                row = gap.sample(binary, cpus, arm, tool, path, case)
                                counts = atomic_sites.symbolize(binary / 'counted', path)
                                row['operations'] = counts
                                row['rmw'] = sum(counts[k] for k in atomic_sites.OPS[1:atomic_sites.OPS.index('lock')])
                                assert bool(counts['queue_visit']) == (arm in MOVING)
                                assert row['sent'] == row['latency_samples'] == row['replies'] == 50000
                        except (Failure, subprocess.SubprocessError) as error:
                            row = dict(valid=False, failure=str(error))
                        complete &= row['valid']
                        record(tool=tool, n=n, conns=conns, arm=arm, **row)
                    common[conns] += int(complete)
                print(tool, n, common, flush=True)
            if len(common) != 2 or min(common.values()) < required:
                raise Failure(f'too few common {tool} rounds: {common}')

        for n in range(3):
            for arm in MOVING[n:] + MOVING[:n]:
                cmd = [tree / f'probe-{arm}', 'proto']
                a, z = (b.traced(arm, 'sleep', count, probe=cmd, cpus=cpus[0]) for count in (500, 1000))
                record(tool='sleep', n=n, arm=arm, small=a, large=z, slope=(sum(z.values()) - sum(a.values())) / 500)
        for mode, cores in [('two', cpus[0]), ('one', cpus[0][:1]), ('half', cpus[0][:1])]:
            quota = group if mode == 'half' else None
            if quota:
                subprocess.run(['sudo', 'tee', group / 'cpu.max'], input=b'50000 100000\n', check=True)
            for arm in MOVING:
                cmd = [tree / f'probe-{arm}', 'proto']
                row = help_sample(cmd, ['env', 'PROTO_WATCH_US=0', *cmd], cores, 2, b.HELP_BLOCKS,
                                  out / f'help-{mode}-{arm}.txt', quota)
                record(tool='help', mode=mode, arm=arm, **row)
                if row['lost'] or (quota and not row['throttled_us']) or row['plant_held_us'] < 25000:
                    raise Failure(f'invalid help control: {mode} {arm}')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--out', type=Path)
    parser.add_argument('--group', type=Path)
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    if not args.check and not (args.group and args.out and b.ARM and b.LINUX and os.getenv('GITHUB_ACTIONS') == 'true'
                               and 'atomics' in Path('/proc/cpuinfo').read_text().split()):
        parser.error('requires hosted ARM64 Linux with LSE')
    os.environ.update(CARGO_BUILD_JOBS='4', PROTO_CANDIDATE_LAYOUT='shared', RITSU_TEST_CANDIDATE_LAYOUT='shared', LC_ALL='C')
    with TemporaryDirectory() as tmp:
        tree = Path(tmp).resolve()
        hashes = build(tree, args.out, args.check)
        if not args.check:
            screen(tree, args.out.resolve(), args.group, hashes)
