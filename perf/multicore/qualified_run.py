"""Collect one approved paid host's public-core samples with the existing fixtures."""
import argparse
from argparse import Namespace
import csv
import hashlib
import itertools
import json
import os
from pathlib import Path
import platform
import signal
import subprocess
import tempfile

import measure  # Sets the perf import path.
import spread
import protocells as protocol
from protocol_controls import screen
from qualification import BUDGET, CAPACITY, source
from replacement_atomic import ARM_RUST, NAME as ATOMIC_RECEIPT, X64_RUST, record, require
from replacement_judge import MISS, PASS, paid_capacity_metrics, paid_capacity_vote

ROUNDS, SECONDS = 10, 4
CAPACITY_ARMS = (*protocol.CONTROL_ARMS, 'candidate')


def capacity(built, out, slot, approval, arch):
    machine = measure.cores()
    groups = next(([list(map(str, entry['cpus'])) for entry in machine if entry['node'] == node]
                   for node in sorted({core['node'] for core in machine})
                   if sum(entry['node'] == node for entry in machine) >= 5), [])
    if len(groups) < 5:
        raise ValueError('capacity requires one server and four separate physical client cores')
    server, clients = groups[0][0], [group[0] for group in groups[1:5]]
    cpus = server, clients, 1
    meta = dict(approval, host=slot, arch=platform.machine(), profile='paid-capacity',
                toolchain=measure.baseline.RUST, server_cpus=server, client_cpus=clients, core_groups=groups,
                workers=1, lanes=16, rounds=ROUNDS, seconds=SECONDS,
                sha256={arm: hashlib.sha256(binary.read_bytes()).hexdigest() for arm, binary in built.items()})
    (out / 'protocol-build.json').write_text(json.dumps(meta, indent=2) + '\n')
    record(out, meta['toolchain'], built)
    signal.signal(signal.SIGALRM, protocol.timeout)
    votes = {}
    with (out / 'protocol-cells.csv').open('w', newline='') as stream:
        writer = csv.DictWriter(stream, protocol.FIELDS + ['phase'])
        writer.writeheader()

        def collect(stack, cell, arms, phase):
            blocks = {}
            count = protocol.request_count(stack, cell, 'capacity', SECONDS)
            for rnd in range(1, ROUNDS + 1):
                block = blocks[rnd] = {}
                turn = (rnd + slot) % len(arms)
                for arm in arms[turn:] + arms[:turn]:
                    tags = dict(protocol=stack, cell=cell, load='capacity', host=slot, round=rnd,
                                arm=arm, offered=count, phase=phase)
                    signal.alarm(60)
                    try:
                        sample = protocol.sample(built, arm, stack, cell, 'capacity', cpus, False, SECONDS, headroom=True)
                    except (ValueError, OSError, RuntimeError) as error:
                        writer.writerow(tags | dict(valid=0, failure=str(error)))
                        stream.flush()
                        raise
                    finally:
                        signal.alarm(0)
                    writer.writerow(tags | sample)
                    stream.flush()
                    block[arm] = {k: str(v) for k, v in sample.items()}
            return blocks

        for stack, cell in CAPACITY[arch]:
            label = f'{stack}/{cell}'
            rows = collect(stack, cell, protocol.CONTROL_ARMS, 'controls')
            equal, plants, common, _ = screen({slot: rows}, cell, 1, 'capacity')
            if equal != PASS or set(plants) != set(paid_capacity_metrics(cell)) or any(v != MISS for v in plants.values()):
                votes[label] = ['no verdict: unfit calibration', common, plants]
            else:
                votes[label] = paid_capacity_vote(cell, collect(stack, cell, CAPACITY_ARMS, 'candidate'))
            print(label, votes[label], flush=True)
    (out / 'capacity-verdict.json').write_text(json.dumps(votes, indent=2) + '\n')
    return all(vote[0] == PASS for vote in votes.values())


def tcp_binaries(candidate_tree, temp):
    baseline = measure.baseline
    for tree, target, bins in ((protocol.ROOT, baseline.RELEASE.parent, ('server', 'bench', 'multicore_client')),
                               (candidate_tree, temp / 'tcp', ('server', 'bench'))):
        subprocess.run(['cargo', '+' + baseline.RUST, 'build', '--locked', '--release',
                        '--manifest-path', tree / 'perf/baseline/Cargo.toml', '--target-dir', target,
                        *itertools.chain.from_iterable(('--bin', name) for name in bins)], check=True)
    return temp / 'tcp/release'


def run(out):
    approval = json.loads(os.environ['APPROVAL'])
    arch, slot = os.environ['HOST_ARCH'], int(os.environ['HOST_SLOT'])
    host_arch, rust = ('aarch64', ARM_RUST) if arch == 'arm64' else ('x86_64', X64_RUST)
    if (arch not in BUDGET or slot not in (1, 2, 3) or platform.machine() != host_arch or measure.baseline.RUST != rust
            or os.getenv('ARM_MODE') != 'paid-qualifying' or os.getenv('GITHUB_RUN_ATTEMPT') != '1'
            or approval['run'] != os.getenv('GITHUB_RUN_ID') or approval['harness'] != protocol.git(protocol.ROOT, 'rev-parse', 'HEAD')):
        raise ValueError('not the approved paid job, checkout or toolchain')
    source(approval['candidate'], approval['present'])
    (out / 'approval.json').write_text(json.dumps(approval | dict(arch=arch, host=slot), indent=2) + '\n')
    if arch == 'x64' and (reasons := measure.doubts(measure.cores())):
        raise ValueError('not measured: ' + ' and '.join(reasons))
    with tempfile.TemporaryDirectory() as temp:
        temp = Path(temp)
        bins = temp / 'binaries'
        bins.mkdir()
        candidates = (protocol.ROOT, approval['candidate'])
        built = protocol.build(candidates, approval['harness'], temp / 'receive', bins, False, arms=CAPACITY_ARMS)
        successful = True
        if arch == 'arm64':
            replacement = tcp_binaries(bins / 'source', temp)
            args = Namespace(commit=approval['candidate'], replacement=replacement, shared=False, out=out / 'spread', rounds=ROUNDS)
            successful &= spread.run(args) == 0
            args.__dict__.update(out=out / 'set', workers=spread.WORKERS, rounds=measure.ROUNDS, minutes=20,
                                 early=False, quick=True, only=None)
            record(args.out, rust, {f'{kind}/{arm}': measure.workload_program(args, kind, arm)[-2]
                                   for kind in ('server', 'bench') for arm in measure.PUBLIC})
            successful &= measure.run(args) == 0
        successful &= capacity(built, out, slot, approval, arch)
    return 0 if successful else 2


def report(root):
    jobs, slots, approvals = [], set(), set()
    passed = True
    for path in sorted(root.glob('*/approval.json')):
        info = json.loads(path.read_text())
        host, arch = info.pop('host'), info.pop('arch')
        if (arch, host) in slots:
            raise ValueError('duplicate paid host slot')
        slots.add((arch, host))
        approvals.add(json.dumps(info, sort_keys=True))
        folder = path.parent
        runner = json.loads((folder / 'runner.json').read_text())
        if (runner['environment'] != 'self-hosted' or runner['arch'] != ('aarch64' if arch == 'arm64' else 'x86_64')
                or not 0 < runner['seconds'] <= BUDGET[arch][0] * 60):
            raise ValueError('wrong paid runner or missing bounded timing')
        meta = json.loads((folder / 'protocol-build.json').read_text())
        if (meta['candidate'] != info['candidate'] or meta['present'] != info['present'] or meta['host'] != host
                or meta['profile'] != 'paid-capacity' or meta['toolchain'] != (ARM_RUST if arch == 'arm64' else X64_RUST)
                or meta['sha256']['present'] != meta['sha256']['present-again']):
            raise ValueError('wrong paid capacity build receipt')
        rows = json.loads((folder / 'capacity-verdict.json').read_text())
        print(arch, host, 'capacity', rows)
        passed &= rows.keys() == {f'{p}/{c}' for p, c in CAPACITY[arch]} and all(v[0] == PASS for v in rows.values())
        if arch == 'arm64':
            for phase, keys in (('', CAPACITY_ARMS), ('spread', [f'server/{a}' for a in (*measure.PUBLIC, measure.ONE)]),
                                ('set', [f'{k}/{a}' for k in ('server', 'bench') for a in measure.PUBLIC])):
                receipt = json.loads((folder / phase / ATOMIC_RECEIPT).read_text())
                require(receipt, info['harness'], ARM_RUST, keys)
            sized = json.loads((folder / 'set/machine.json').read_text())
            spread_info = json.loads((folder / 'spread/machine.json').read_text())
            passed &= (sized['workers'] == list(spread.WORKERS) and sized['failures'] == 0
                       and sized['complete_rounds'] >= measure.FEWEST
                       and all(m['commit'] == info['candidate'] and m['shared'] is False for m in (sized, spread_info))
                       and spread_info['pilot'] is False and spread_info['failures'] == 0)
            jobs.append(measure.load(folder / 'spread')[0])
    if len(approvals) != 1 or slots != set(itertools.product(BUDGET, (1, 2, 3))) or len(jobs) != 3:
        raise ValueError('need all six hosts from one approved paid reservation')
    duplicate = ('candidate, again', 'candidate')
    result = (spread.condition(jobs, 'candidate', duplicate), spread.one_start(jobs, 'candidate', duplicate))
    print('ARM64 8/12-worker spread, usual reference and one start:', *result)
    print('Inspect the paired set and raw receipts separately; this is not an adoption verdict.')
    return 0 if passed and result == ('yes', 'yes') else 2


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('command', choices=('run', 'report'))
    p.add_argument('--out', type=Path, required=True, help='job output or downloaded artifact root')
    args = p.parse_args()
    return (run if args.command == 'run' else report)(args.out)


if __name__ == '__main__':
    raise SystemExit(main())
