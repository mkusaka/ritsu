"""Free-host screen of the portable changes against the merge and both runtime controls."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory

import baseline as b
import protocells as h
from help_cost import cpu_list
from replacement_judge import small_load_ok
from swap_checks import help_sample
from tokio_sites import BEFORE as BASE

ARMS = {'present': 'ritsu', 'tokio': 'tokio', 'before': b.CANDIDATE + '+' + BASE, 'after': b.CANDIDATE}
ECHO = [case for case in b.EVERY if case[0] in ('burst-5000-64', 'single-5000-64')]


def build(folder):
    b.build()
    b.build_prototypes(tuple(ARMS.values()))
    target = folder / 'http'
    http = h.build(None, BASE, target, folder, False, prototype=True)
    http['after'] = http.pop('candidate')
    # Use the same protocol driver and baseline client against the archived candidate.
    before = b.HOME / 'target/at' / BASE
    b.run('git', 'diff', '--exit-code', BASE, 'HEAD', '--', 'perf/receive')
    subprocess.run(['cargo', '+' + b.RUST, 'build', '--release', '--locked', '--target-dir', target,
                    '--bin', 'protocells', '--features', 'replacement-candidate'], cwd=before / 'perf/receive',
                   env=os.environ | {'PROTOCELLS_ARM': 'candidate'}, check=True)
    http['before'] = target / 'release/protocells'
    assert subprocess.check_output([http['before'], 'arm'], text=True).strip() == 'candidate'
    return http


def run(out, host, folder):
    server, client = b.processors()
    server = server[:2]
    quota = Path(os.environ['BASELINE_SERVER_CGROUP'])
    assert len(server) == 2 and client and b.physical_cpus(server).isdisjoint(b.physical_cpus(client))
    assert (quota / 'cpu.max').read_text().split() == ['50000', '100000']
    b.PACED_WINDOW = 10000
    os.environ['PROTO_CANDIDATE_LAYOUT'] = 'shared'
    (out / 'receipt.json').write_text(json.dumps(dict(host=host, server=server, client=client, base=BASE)))
    http = build(folder)
    failed = False
    with (out / 'samples.jsonl').open('w', buffering=1) as records:
        def take(cell, get):
            nonlocal failed
            try:
                row = get()
            except (ValueError, RuntimeError, subprocess.SubprocessError, b.defaults.Failure) as error:
                row = dict(valid=False, failure=str(error))
                print(cell, arm, n, error, flush=True)
            failed |= not row['valid']
            records.write(json.dumps(dict(cell=cell, arm=arm, n=n, **row)) + '\n')

        arms = (*ARMS, 'present@again', 'after@again')
        for n in range(10):
            k = (host + n) % len(arms)
            for arm in arms[k:] + arms[:k]:
                runtime = ARMS[arm.partition('@')[0]]
                for case in ECHO:
                    def echo():
                        row = b.socket_sample(case, runtime, (server, client))
                        row['isolated'] = True
                        row['valid'] = (row['sent'] == row['latency_samples'] == row['replies'] == 50000
                                        and small_load_ok(row, case[0].startswith('burst')))
                        return row
                    take(case[0], echo)
                if '@' in arm:
                    continue

                def request():
                    row = h.sample(http, arm, 'h1', '64', 'closed', (cpu_list(server), str(client[0]), 2, None),
                                   False, 2, serial=True)
                    return dict(row, cpu_us=row['cpu_ns_per_request'] / 1000, p99_us=row['p99_ns'] / 1000)
                take('http1', request)
                if n or arm == 'tokio':
                    continue
                command = b.program('probe', runtime)
                plant = b.program('probe', runtime + '@0') if b.is_prototype(runtime) else None
                for mode, cpus, group in [('two', server, None), ('one', server[:1], None), ('half', server[:1], quota)]:
                    def held():
                        row = help_sample(command, plant, cpus, 2, b.HELP_BLOCKS, out / f'{mode}-{arm}.txt', group)
                        row['valid'] = (not row['lost'] and (not group or row['throttled_us'] > 0)
                                        and (not plant or row['plant_held_us'] >= 25000))
                        return row
                    take('held-' + mode, held)
            print('round', n, flush=True)
    return int(failed)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--host', type=int, choices=range(1, 6), required=True)
    parser.add_argument('--out', type=Path, required=True)
    args = parser.parse_args()
    if os.getenv('GITHUB_ACTIONS') != 'true' or sys.platform != 'linux':
        parser.error('requires free hosted Linux')
    with TemporaryDirectory(dir='.') as tmp:
        raise SystemExit(run(args.out, args.host, Path(tmp).resolve()))
