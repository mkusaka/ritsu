"""Reduce the sleep-parts pilot artifacts. Do not count a partial duplicate pair."""
from collections import Counter, defaultdict
import json
from pathlib import Path
import re
from statistics import median
import sys

from sleep_parts import CELLS, ECHO


def screen(trial, base):
    if any(len(samples) != 2 for samples in trial + base):
        return '—'
    ratio = median(median(a) / median(b) for a, b in zip(trial, base, strict=True))
    limit = max(1.01, *(median(max(s) / min(s) for s in arm) for arm in (trial, base)))
    return f'{ratio:.6f}/{limit:.6f}' + ('!' if ratio > limit else '')


def site(stack):
    """Use the first identifiable inline frame. Do not charge generic clocks to timers."""
    lines = stack.splitlines()
    for symbol, path in zip(lines[::2], lines[1::2], strict=True):
        if re.search(r'__aarch64_(ld|cas|swp)', symbol):
            return 'outlined'
        if 'collections::btree::' in symbol or '(std::time::Instant, u64)' in symbol:
            return 'store'
        if 'raw_waker::' in symbol:
            return 'task'
        if '/baseline/src/bin/probe.rs:' in path:
            return 'probe'
        if 'ritsu-core-proto/src/' not in path:
            continue
        file = path.split('ritsu-core-proto/src/')[1].split(':')[0]
        if file == 'timers/deadline.rs' or (file == 'timers.rs' and re.search(r'::(first|read_first|take_due)$', symbol)):
            return 'scan'
        if file.startswith('timers'):
            return 'store'
        if file in ('marks.rs', 'duty.rs', 'runtime/alarm_look.rs', 'runtime/lookout.rs', 'runtime/self_wait.rs'):
            return 'attendance'
        if file == 'driver.rs' and re.search(r'::(alarm|cover_first|attend|begin_event_wait|end_event_wait)$', symbol):
            return 'attendance'
        if file == 'runtime/queue.rs' or (file == 'runtime.rs' and re.search(
                r'::(schedule|lock_counted|lock|steal|place|give|distribute|push_woken|pop|search|tell|offer)\b', symbol)):
            return 'queue'
        if file.startswith('task') or symbol.endswith(('::run', '::deliver')):
            return 'task'
        return 'other'
    return 'other'


def store_role(stack):
    for symbol in stack.splitlines()[::2]:
        if 'timers::' in symbol:
            if '::cancel' in symbol:
                return 'cancel'
            if '::add' in symbol:
                return 'add'
            if re.search(r'::(detach|fire|pop_due|take_due)\b', symbol):
                return 'detach'
        if 'collections::btree::' in symbol and '::insert' in symbol:
            return 'add'
    return 'unassigned'


def report(roots):
    hosts = []
    profiles = defaultdict(list)
    stores = defaultdict(Counter)
    revisions = {(root / 'environment.txt').read_text().splitlines()[0] for root in roots}
    if len(revisions) != 1:
        raise ValueError('mixed revisions within architecture')
    print(revisions.pop())
    for root in roots:
        rows = defaultdict(dict)
        for line in (root / 'parts.jsonl').read_text().splitlines():
            row = json.loads(line)
            cell, tool, arm, n = (row[key] for key in ('cell', 'tool', 'arm', 'round'))
            series = rows[cell, tool, arm]
            if n in series or (tool in ('echo', 'trace') and n not in (0, 1)):
                raise ValueError(f'invalid round {cell} {tool} {arm} {n}')
            series[n] = row
        hosts.append(rows)
        for arm in ('base', 'old', 'trial'):
            counts = Counter()
            for n in range(3):
                bins = json.loads((root / f'{arm}-{n}.json').read_text())
                if sum(k for k, _ in bins) != rows['sleep-10000', 'profile', arm][n]['samples']:
                    raise ValueError('incomplete histogram')
                for k, stack in bins:
                    group = site(stack)
                    counts[group] += k
                    if group == 'store':
                        stores[arm][store_role(stack)] += k
            profiles[arm].append(counts)
    for tool, metric in [('echo', 'cpu'), ('echo', 'p99'), ('trace', 'calls')]:
        print(metric, *CELLS)
        for arm, ref in [*((a, 'base') for a in ECHO[1:]), ('offer', 'mark'), ('wait', 'mark'),
                         ('pair', 'offer'), ('pair', 'wait'), ('api', 'pair'), ('old', 'api'), ('direct', 'trial')]:
            def samples(cell, name):
                return [[r[metric] for r in host[cell, tool, name].values()] for host in hosts]
            print(f'{arm}/{ref}', *(screen(samples(c, arm), samples(c, ref)) for c in CELLS))
    keys = ('store', 'scan', 'attendance', 'queue', 'task', 'probe', 'outlined', 'other')
    print('profile samples', *keys)
    for arm, counts in profiles.items():
        print(arm, sum(c.total() for c in counts), *(f'{median(100 * c[k] / c.total() for c in counts):.1f}' for k in keys))
        print('store PCs', dict(stores[arm]))


if __name__ == '__main__':
    assert screen([[1, 1.04]] * 5, [[1, 1]] * 5) == '1.020000/1.040000'
    assert screen([[1.02, 1.02]] * 5, [[1, 1]] * 5) == '1.020000/1.010000!'
    assert screen([[1]] * 5, [[1, 1]] * 5) == '—'
    for suffix in ('', '-arm'):
        print('ubuntu-24.04' + suffix)
        report([Path(sys.argv[1]) / f'sleep-parts-ubuntu-24.04{suffix}-{h}' for h in range(1, 6)])
