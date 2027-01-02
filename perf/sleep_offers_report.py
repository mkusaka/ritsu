"""Reduce sleep-offers artifacts. Counts are totals; performance contrasts pair within host."""
from collections import Counter, defaultdict
from pathlib import Path
from statistics import median
import sys

import sleep_wakes
from sleep_gate_report import read
from sleep_offers import ARMS
from sleep_parts_report import screen


def attribution(roots):
    counts = defaultdict(Counter)
    completed = []
    for root in roots:
        folder = root / 'wakes'
        if (root / 'invalid-count.txt').exists():
            print('invalid count', root.name, (root / 'invalid-count.txt').read_text())
            continue
        start, end, result = (folder / 'result').read_text().splitlines()
        n, least = map(int, result.split())
        assert start == 'WINDOW_BEGIN' and end == 'WINDOW_END' and n >= 100 * least > 0
        completed.append((n, least))
        for name, row in sleep_wakes.report(folder, verbose=False).items():
            if ':' in name:
                assert row['hit'] == sum(row[k] for k in ('empty', 'open', 'fits', 'uncertain'))
            counts[name].update(row)
    print('attribution hosts', len(completed), 'completions', sum(n for n, _ in completed),
          'least', min((least for _, least in completed), default=None))
    fields = 'waits wake hit empty empty_to_event poll due steal issuer_drained fits uncertain open'.split()
    print('rule', *fields)
    for key, row in sorted(counts.items()):
        print(key, *(row[k] for k in fields))
    print('sum', *(sum(row[k] for row in counts.values()) for k in fields))


def report(roots):
    hosts = [read(root) for root in roots]
    attribution(roots)

    def pairs(arm, tool, field):
        result = []
        for host in hosts:
            group = host['sleep-1' if tool == 'calls' else 'sleep-100', tool, arm]
            if set(group) != {0, 1}:
                return []
            result.append([row[field] if field != 'futex' else 1000 * row['detail'].get(field, 0) / row['n']
                           for row in group.values()])
        return result

    for tool, field in [('steady', 'futex'), ('sleep', 'cpu'), ('sleep', 'p99'), ('calls', 'calls')]:
        print(field, 'median maximum ratio/spread vs candidate vs moving base')
        for arm in ARMS:
            samples = pairs(arm, tool, field)
            if not samples:
                print(arm, 'incomplete')
                continue
            controls = [pairs(ref, tool, field) for ref in ('trial', 'base')]
            print(arm, f'{median(map(median, samples)):.6f}', max(map(max, samples)),
                  *(screen(samples, ref) if ref else 'incomplete' for ref in controls))
    for arm in ARMS[1:]:
        print('held', arm, 'two one half (worst adjusted p99 us)')
        for work in ('help', 'help-bare', 'held-timer', 'held-socket', 'held-forward'):
            maxima = []
            for mode in ('two', 'one', 'half'):
                rows = [host[f'{work}-{mode}', 'held', arm].get(0) for host in hosts]
                if any(not r or r['blocks'] != 200 or r['lost'] or (mode == 'half' and not r['throttled_us']) for r in rows):
                    maxima.append('incomplete')
                else:
                    maxima.append(max(r['held_p99_us'] for r in rows))
            print(work, *maxima)


if __name__ == '__main__':
    base = Path(sys.argv[1])
    groups = [[base / f'sleep-offers-ubuntu-24.04{arch}-{i}' for i in range(1, 6)] for arch in ('', '-arm')]
    if len({(path / 'environment.txt').read_text().splitlines()[0] for roots in groups for path in roots}) != 1:
        raise ValueError('mixed revisions')
    for roots in groups:
        report(roots)
