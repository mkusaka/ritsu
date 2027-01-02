"""Replay Attempt 1 samples without filling in a missing same-configuration repeat."""
import argparse
import importlib
import itertools
from pathlib import Path
import subprocess
import sys

REVISION = 'a7e91fa624f75ec4da6a4164a7fa48fc81f7ed3645b176ddef5b8e4b84eacd1c'


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('judge', type=Path, help='perf directory archived from the revision')
    p.add_argument('hostpair', type=Path)
    p.add_argument('roots', type=Path, nargs='+', help='four separate Actions run directories')
    args = p.parse_args()
    sys.path.insert(0, str(args.judge.resolve()))
    old = importlib.import_module('replacement_judge')
    evidence = old.Evidence(args.roots, REVISION)
    if sum(len(hosts) for hosts in evidence.samples.values()) == 0:
        p.error('no exact-revision samples found')
    cases = []
    for arch, case in itertools.product(old.ARCHES, ('burst-5000', 'burst-5000-64', 'single-5000', 'single-5000-64')):
        key = ('any', arch, 2, case)
        valid = lambda row, case=case: old.small_load_ok(row, case.startswith('burst'))
        cases.append((key, {'cpu_us': ('<', 1.03, 0)}, valid, old.CONTROLS, None))
        if case.startswith('single'):
            cases.append((key, {'p99_us': old.SLOWER}, valid, old.CONTROLS[:1], None))
    for arch, width, scenes in (('x86_64', 1, old.DEPTH_ONE), ('aarch64', 2, old.DEPTH)):
        def valid(row, width=width):
            return (old.num(row.get('counts')) == 1 and row.get('isolated') and
                    old.has(row, 'client_busiest', 'client_lag_us', 'max_us', 'fewest_of_a_connection', 'busy_workers') and
                    0 < old.num(row['client_busiest']) < .9 and old.num(row['client_lag_us']) <= 100 and
                    old.num(row['fewest_of_a_connection']) > 0 and old.num(row['busy_workers']) >= width * .9)
        for case in scenes:
            cases.append((('depth', arch, width, case), {'cpu_us': ('<', 1.03, 0), 'p99_us': ('<', 1.03, 0),
                          'per_second': ('>', .98, 0)}, valid, old.CONTROLS, f'{evidence.candidate}@h32'))
    print('screen\tarch\tcell\tcontrol\tmetric\thistorical\tlegacy_valid_hosts\tstrict\tmatched\tmissing\trejected')
    for key, metrics, valid, controls, alternate in cases:
        hosts = evidence.samples.get(key, {})
        for control in controls:
            other = next(other for other in old.CONTROLS if other != control)
            legacy, _, stats = old.screened(hosts, (control, other, evidence.candidate), metrics, valid,
                                             count=old.STAGE1_HOSTS, again=alternate)
            for metric, (direction, limit, _) in metrics.items():
                history = legacy if legacy == old.OPEN else old.screened(
                    hosts, (control, other, evidence.candidate), {metric: metrics[metric]}, valid,
                    count=old.STAGE1_HOSTS, again=alternate)[0]
                lines = []
                for host, rounds in hosts.items():
                    for round_id, arms in rounds.items():
                        for arm, label in ((control, 'a'), (evidence.candidate, 'b')):
                            if arm not in arms:
                                continue
                            row = arms[arm]
                            value = old.num(row.get(metric))
                            if row.get('duplicate'):
                                value = '!duplicate-in-archive'
                            elif not valid(row) or not value or not all(old.num(row.get(m)) for m in metrics):
                                value = '!legacy-invalid'
                            lines.append(f'{host}\t{round_id + 1}\t{label}\t{arm}\t{value}')
                # For rates the historical .98 is the reciprocal of a cost limit.
                budget = 100 * (limit - 1 if direction == '<' else 1 / limit - 1)
                run = subprocess.run([args.hostpair.resolve(), str(old.STAGE1_HOSTS), str(old.SCREEN_ROUNDS),
                                      'lower' if direction == '<' else 'higher', str(budget), 'allow'],
                                     text=True, input='\n'.join(lines), capture_output=True, check=True)
                verdict, _, *reports = run.stdout.splitlines()
                counts = (tuple(map(int, line.split('\t')[1:4])) for line in reports)
                print(key[0], key[1], key[3], control, metric, history, len(stats[0]), verdict.split()[0],
                      *(sum(values) for values in zip(*counts, strict=True)), sep='\t')


if __name__ == '__main__':
    main()
