"""Compare one burst intervention with stock, present Ritsu and Tokio."""
import argparse
import csv
import json
from pathlib import Path
import shutil
import subprocess
import tempfile

import baseline as b
from defaults import Failure
from replacement_judge import small_load_ok
from replacement_pilot import STOCK, WINDOW, count_sample, help_rows


CELLS = ('burst-5000', 'burst-5000-64', 'single-5000', 'single-5000-64')
VARIANTS = ('reuse-steal', 'one-task')
RUNTIME = 'crates/ritsu-core-proto/src/runtime.rs'
QUEUE = 'crates/ritsu-core-proto/src/runtime/queue.rs'
HERE = Path(__file__).resolve().parent


def apply(tree, patch, *, reverse=False):
    command = ['git', 'apply']
    if reverse:
        command.append('--reverse')
    subprocess.run(command, cwd=tree, input=patch, check=True)


def build_candidates(scratch, variant):
    tree = scratch / 'source'
    tree.mkdir()
    subprocess.run(['tar', '-x', '-C', tree], input=subprocess.check_output(['git', 'archive', STOCK]), check=True)
    target = scratch / 'target'
    if variant == 'reuse-steal':
        patch = subprocess.check_output(['git', 'diff', STOCK, 'HEAD', '--', RUNTIME, QUEUE])
    else:
        patch = HERE.joinpath('replacement-one-task.patch').read_bytes()
    if not patch:
        raise SystemExit('the trial source is missing')
    alloc = HERE.joinpath('replacement-allocator-metrics.patch').read_bytes()
    for arm in (b.CANDIDATE, variant):
        result = scratch / arm
        result.mkdir()
        if arm == variant:
            apply(tree, patch)
        for profile in ('timing', 'counts'):
            counted = profile == 'counts'
            features = 'proto-candidate,proto-counters' if counted else 'proto-candidate'
            if counted:
                apply(tree, alloc)
            b.run('cargo', f'+{b.RUST}', 'build', '--locked', '--release', '--bin', 'server', '--bin', 'probe',
                  '--features', features, '--target-dir', target, cwd=tree / 'perf/baseline')
            shutil.copy2(target / 'release/server', result / profile)
            if counted:
                apply(tree, alloc, reverse=True)
            else:
                shutil.copy2(target / 'release/probe', result / 'probe')


def cases():
    selected = [case for case in b.EVERY if case[0] in CELLS]
    if sorted(case[0] for case in selected) != sorted(CELLS):
        raise SystemExit('missing or duplicate stage 1 cells')
    return selected


def paired_trials(arms, host):
    for number in range(5):
        pivot = (host + number) % len(arms)
        for arm in arms[pivot:] + arms[:pivot]:
            yield number, arm


def collect(out, scratch, cpus, host, variant):
    arms = ('ritsu', 'tokio', b.CANDIDATE, variant)
    failed = False
    with (out / 'samples.csv').open('w', newline='') as output, (out / 'failures.log').open('w') as errors:
        writer = csv.writer(output)
        writer.writerow(('cell', 'arm', 'round', 'tool', 'replies', 'metric', 'value'))

        def record(cell, arm, number, tool, replies, values):
            writer.writerows((cell, arm, number, tool, replies, k, v) for k, v in values.items())
            output.flush()

        def report(cell, arm, number, tool, error):
            nonlocal failed
            failed = True
            msg = f'{cell} {arm} {number} {tool}: {error}'
            print(msg, flush=True)
            print(msg, file=errors, flush=True)

        from replacement_pilot import server_command
        for case in cases():
            cell = case[0]
            for number, arm in paired_trials(arms, host):
                try:
                    row = b.socket_sample(case, arm, cpus, server_command=server_command(arm, scratch))
                    if row['replies'] != 50_000 or not small_load_ok({**row, 'isolated': True}, cell.startswith('burst')):
                        raise Failure('invalid light-load round')
                    record(cell, arm, number, 'timing', 50_000, row)
                except (Failure, OSError, subprocess.SubprocessError) as error:
                    report(cell, arm, number, 'timing', error)
            if cell == 'burst-5000-64':
                ordered = (b.CANDIDATE, variant) if host % 2 else (variant, b.CANDIDATE)
                for arm in ordered:
                    try:
                        replies, row = count_sample(case, arm, cpus, scratch, 'scheduler',
                                                    out / f'{arm}-counters.json', validate=True)
                        record(cell, arm, 0, 'scheduler', replies, row)
                    except (Failure, OSError, subprocess.SubprocessError) as error:
                        report(cell, arm, 0, 'scheduler', error)
        for arm in (b.CANDIDATE, variant):
            try:
                probes = ((arm, scratch / arm / 'probe'),)
                for scene, name, replies, row in help_rows(out, scratch, cpus[0], probes=probes):
                    record(scene, name, 0, 'help', replies, row)
                    if scene == 'help-one-cpu' and row['held_p99_us'] > 3000:
                        report(scene, name, 0, 'help', f'held p99 {row["held_p99_us"]} us exceeds 3000 us')
            except (Failure, OSError, subprocess.SubprocessError) as error:
                report('help', arm, 0, 'help', error)
    return failed


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('variant', choices=VARIANTS)
    p.add_argument('--host', type=int, choices=(1, 2, 3), required=True)
    p.add_argument('--out', type=Path, required=True)
    args = p.parse_args()
    if not b.LINUX:
        p.error('the pilot requires native Linux hosts')
    args.out.mkdir(parents=True, exist_ok=True)
    if any(args.out.iterdir()):
        p.error('use a fresh output directory')
    subprocess.run(['git', 'diff', '--exit-code', STOCK, '--', 'perf/baseline/src', 'perf/baseline/Cargo.toml',
                    'perf/baseline/Cargo.lock', 'perf/src', 'perf/Cargo.toml', 'perf/Cargo.lock',
                    'crates/ritsu', 'Cargo.toml', 'Cargo.lock'], check=True)
    cpus = b.processors()
    server, client = map(b.physical_cpus, cpus)
    if not (server and client and server.isdisjoint(client)):
        p.error('need disjoint physical server and client CPUs')
    (args.out / 'placement.json').write_text(json.dumps(dict(server=cpus[0], client=cpus[1], physical_disjoint=True)) + '\n')
    b.PACED_WINDOW = WINDOW
    b.WARM = 500
    b.run('cargo', f'+{b.RUST}', 'build', '--locked', '--release', '--bin', 'server', '--bin', 'multicore_client', cwd=b.HOME)
    with tempfile.TemporaryDirectory() as directory:
        scratch = Path(directory)
        build_candidates(scratch, args.variant)
        return collect(args.out, scratch, cpus, args.host, args.variant)


if __name__ == '__main__':
    raise SystemExit(main())
