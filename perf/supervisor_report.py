"""Reduce one supervisor screen, never pool hosts or substitute unpaired rounds."""
import argparse
import json
from pathlib import Path
from statistics import mean, median

from fresh_lifecycle import ARMS


def paired(rows, trial, reuse):
    arms = (*ARMS, trial)
    cells = {}
    for row in rows:
        if row['reuse'] != reuse:
            continue
        key = row['label'], row['round'], row['arm']
        if key in cells:
            raise ValueError(f'duplicate {key}')
        if row['errors'] or row['requests'] != 1000 or row['accepted'] != row['replied_connections'] or row['accepted'] != (0 if reuse else 1000):
            raise ValueError(f'incorrect connection counts {key}')
        cells[key] = row
    if len(cells) != 40:
        raise ValueError('missing starts')
    common = {label: [n for n in range(5) if all(cells[label, n, a]['valid'] for a in arms)] for label in 'AB'}
    if min(map(len, common.values())) < 3:
        return dict(common=common)
    result = dict(common=common)
    for metric, field in [('cpu', 'cpu_ns_per_request'), ('p99', 'p99_ns')]:
        med = {a: [median(cells[l, n, a][field] for n in ns) for l, ns in common.items()] for a in arms}
        value = {a: mean(v) for a, v in med.items()}
        lo, hi = sorted(med['candidate'])
        result[metric] = dict(labels=med, spread=(hi - lo) / value['candidate'],
                              **{a: value[trial] / value[a] for a in ARMS})
    return result


def report(root, trial, os):
    fresh, kept = [], []
    for i in range(1, 6):
        path = root / f'handoff-{trial}-{os}-{i}'
        rows = list(map(json.loads, (path / 'native.jsonl').read_text().splitlines()))
        held = json.loads((path / 'held.json').read_text())
        fresh.append(paired(rows, trial, False))
        kept.append(paired(rows, trial, True))
        print(json.dumps(dict(os=os, host=i, held=held, fresh=fresh[-1], kept=kept[-1])))
        if held['lost'] or held['held_p99_us'] > 3000 or held['plant_held_us'] < 25000:
            print(os, 'failed held control', i)
    for name, hosts in [('fresh', fresh), ('kept', kept)]:
        for field in ('cpu', 'p99'):
            good = [r[field] for r in hosts if field in r]
            print(os, name, field, len(good), 'of 5',
                  {a: median(x[a] for x in good) for a in (*ARMS, 'spread')} if good else {})


if __name__ == '__main__':
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('root', type=Path)
    cli.add_argument('trial')
    args = cli.parse_args()
    for runner in ('ubuntu-24.04-arm', 'ubuntu-24.04'):
        report(args.root, args.trial, runner)
