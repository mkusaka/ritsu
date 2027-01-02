"""Replay only protocol control receipts, separately by architecture and placement."""
import argparse
from collections import Counter, defaultdict
from itertools import product
from pathlib import Path

from protocells import CELLS, CONTROL_ARMS, SHIPPED
from replacement_judge import MISS, OPEN, PASS, checked_protocol, csv_rows, json_file, num, protocol_metrics, screened


def screen(hosts, cell, count):
    # The fresh process of the same present binary plays the role under test.
    arms = ('present', 'tokio', 'present-again')
    metrics = protocol_metrics(cell)
    common = {h: {r: block for r, block in rounds.items() if all(
        a in block and checked_protocol(block[a]) and not block[a].get('duplicate')
        for a in CONTROL_ARMS)} for h, rounds in hosts.items()}
    equal, ratios, _ = screened(common, arms, metrics, checked_protocol, count=count)
    plants = {}
    for metric, (direction, _, _) in metrics.items():
        planted = {h: {r: {**block, 'present-again': {**block['present-again'],
            metric: float(block['present-again'][metric]) * (1.15 if direction == '<' else .85)}}
            for r, block in rounds.items()} for h, rounds in common.items()}
        plants[metric], _, _ = screened(planted, arms, {metric: metrics[metric]}, checked_protocol, count=count)
    return equal, plants, [len(rounds) for rounds in common.values()], ratios


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--revision', required=True)
    p.add_argument('--arch', choices=('x86_64', 'aarch64'), required=True)
    p.add_argument('--workers', type=int, choices=(1, 2), required=True)
    p.add_argument('--lanes', type=int, choices=(8, 16), default=16)
    p.add_argument('--hosts', type=int, default=3)
    p.add_argument('roots', type=Path, nargs='+')
    args = p.parse_args()
    if args.hosts < 3:
        p.error('need at least three distinct hosts')
    cells = defaultdict(lambda: defaultdict(lambda: defaultdict(dict)))
    for path in sorted({f for root in args.roots for f in root.rglob('protocol-cells.csv')}):
        info = json_file(path.with_name('protocol-build.json'))
        if not (info.get('calibration') and info.get('headroom') and not info.get('smoke') and
                info['present'] == info['candidate'] == args.revision and info['arch'] == args.arch and
                info['toolchain'] == '1.101.0' and info['rounds'] == 10 and info['seconds'] == 2 and
                info['workers'] == args.workers and info['lanes'] == args.lanes):
            raise ValueError(f'different revision or calibration profile: {path}')
        for row in csv_rows(path):
            key = row['protocol'], row['cell'], row['load']
            if row['arm'] not in CONTROL_ARMS or row['host'] != str(info['host']):
                raise ValueError(f'wrong arm or host: {path}')
            block = cells[key][row['host']][row['round']]
            if row['arm'] in block:
                raise ValueError(f'duplicate calibration receipt: {path}')
            block[row['arm']] = row
    totals = Counter()
    for key in product(SHIPPED, CELLS, ('closed', 'paced')):
        if key not in cells:
            totals['missing'] += 1
            print('/'.join(key), 'missing')
            continue
        hosts = cells[key]
        equal, plants, rounds, ratios = screen(hosts, key[1], args.hosts)
        failures = Counter(reason for host in hosts.values() for block in host.values() for row in block.values()
                           for reason in ('cpu', 'late', 'reply') if
                           {'cpu': (num(row['client_cpu']) or 0) > .9, 'late': (num(row['lag99_ns']) or 0) > 100000,
                            'reply': bool(row['failure'] or row['errors'] != '0')}[reason])
        missed = [m for m, status in plants.items() if status != MISS]
        status = equal if equal != PASS else 'plant escaped' if missed else PASS
        totals[status] += 1
        print('/'.join(key), status, 'common', rounds, 'invalid', dict(failures), 'unseen', ','.join(missed) or '-',
              'ratios', {m: round(v[0], 3) for m, v in ratios.items()})
    print(dict(totals))
    return 0 if totals == {PASS: len(SHIPPED) * len(CELLS) * 2} else 2


if __name__ == '__main__':
    raise SystemExit(main())
