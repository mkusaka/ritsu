"""Read five complete host directories per architecture; never impute a missing pair."""
from collections import Counter, defaultdict
import json
from pathlib import Path
import re
from statistics import median
import sys

from sleep_gate import BURST, CONTROL
from sleep_parts import CELLS, b
from sleep_parts_report import screen


def read(root):
    metadata = (root / 'environment.txt').read_text().splitlines()
    placement = json.loads((root / 'placement.json').read_text())
    print(root.name, metadata[0], placement)
    rows = defaultdict(dict)
    for line in (root / 'parts.jsonl').read_text().splitlines():
        row = json.loads(line)
        series = rows[row['cell'], row['tool'], row['arm']]
        n = row['round']
        if n in series:
            raise ValueError('duplicate round')
        if row['tool'] == 'steady' and (row['least'] < 1 or sum(row['detail'].values()) != row['total']):
            raise ValueError('incomplete steady counts')
        series[n] = row
    failures = root / 'invalid.jsonl'
    if failures.exists():
        for line in failures.read_text().splitlines():
            print('invalid', root.name, line)
    return rows


def profile(roots, hosts, arm):
    total = Counter()
    for root, host in zip(roots, hosts, strict=True):
        if host['sleep-10000', 'sites', arm]:
            sites = json.loads((root / f'{arm}-sites.json').read_text())
            if len(sites) != host['sleep-10000', 'sites', arm][0]['n']:
                raise ValueError('incomplete site list')
            helpers = Counter(call[1] for call, stack in sites if re.search(r'ritsu-core-proto/src/timers[./]', stack))
            print(root.name, arm, 'static timer sites', helpers)
        for n in host['sleep-10000', 'stacks', arm]:
            stack = (root / f'{arm}-{n}.stacks').read_text()
            for block in re.split(r'\n\s*\n', stack.strip()):
                lines = block.splitlines()
                if 'cpu-clock' not in lines[0]:
                    raise ValueError('unexpected stack format')
                total['records'] += 1
                if len(lines) == 1:
                    total['empty'] += 1
                elif 'ritsu_core_proto::timers::' in block or '(std::time::Instant, u64)' in block:
                    total['timer'] += 1
                    if '::btree::' in block and '::insert' in block:
                        total['insert'] += 1
                    elif re.search(r'::(pop_due|fire_prefix|fire|remove|slice_remove|cancel)\b', block):
                        total['removal'] += 1
    print(arm, 'stack counts', total or 'unavailable')


def report(roots, store):
    hosts = [read(path) for path in roots]
    if len(hosts) != 5 or len({(r / 'environment.txt').read_text().splitlines()[0] for r in roots}) != 1:
        raise ValueError('need five hosts at one revision')
    rows = [r for h in hosts for series in h.values() for r in series.values()]
    print('counts', Counter(r['tool'] for r in rows))

    def samples(cell, tool, arm, key):
        groups = [h[cell, tool, arm] for h in hosts]
        n = {'echo': 2, 'depth': 2, 'trace': 2, 'scheduler': 1}.get(tool, 3)
        if any(set(g) != set(range(n)) for g in groups):
            return []
        return [[key(row) if callable(key) else row[key] for row in g.values()] for g in groups]

    def ratio(a, ref=None):
        if not a or (ref is not None and not ref):
            return '—'
        values = list(map(median, a))
        if ref is not None:
            values = [x / median(y) for x, y in zip(values, ref, strict=True)]
        return f'{median(values):.6f}'

    def per(key, scale=1000):
        return lambda row: scale * row['detail'].get(key, 0) / row['n']

    for size in ((10000,) if store else (1, 100)):
        cell = f'sleep-{size}'
        tool = 'calls' if size == 1 else 'steady'
        print(cell, 'cpu p99 max calls cpu/base p99/base calls/base cpu/present arms epoll futex per 1k')
        extra = () if store else ('group',) if size == 1 else ('group', 'local', 'both')
        for arm in (*CONTROL, *extra):
            cpu = samples(cell, 'sleep', arm, 'cpu')
            tail = samples(cell, 'sleep', arm, 'p99')
            calls = samples(cell, tool, arm, 'calls')
            worst = samples(cell, 'sleep', arm, 'worst')
            print(arm, ratio(cpu), ratio(tail), max(map(max, worst), default='—'), ratio(calls),
                  ratio(cpu, samples(cell, 'sleep', 'base', 'cpu')), ratio(tail, samples(cell, 'sleep', 'base', 'p99')),
                  ratio(calls, samples(cell, tool, 'base', 'calls')), ratio(cpu, samples(cell, 'sleep', 'ritsu', 'cpu')),
                  *(ratio(samples(cell, tool, arm, per(k))) for k in ('timerfd_settime', 'epoll_pwait', 'futex') if size > 1))
    if store:
        for arm in ('base', 'trial'):
            profile(roots, hosts, arm)
        return
    print('threads: voluntary switches, running ms over 1.8 s')
    for arm in ('ritsu', 'base', 'trial', 'group', 'local', 'both'):
        def total(index, scale):
            return lambda row: sum(thread[index] for thread in row['threads'].values()) / scale
        print(arm, *(ratio(samples('sleep-100', 'threads', arm, total(i, divisor))) for i, divisor in ((4, 1), (3, 1e6))))
    for cell in (*CELLS, *b.DEPTH_ONE):
        tool = 'depth' if cell in b.DEPTH_ONE else 'echo'
        burst = cell.startswith('burst-')
        print(cell, 'cpu p99 rate calls; ! exceeds duplicate spread')
        contrasts = [('trial', 'base'), ('trial', 'ritsu'), ('trial', 'tokio')]
        if burst:
            contrasts += [('previous', 'base'), ('trial', 'previous'), ('poll', 'trial'), ('quiet', 'poll'),
                          ('poll', 'base'), ('quiet', 'base')]
        for arm, ref in contrasts:
            result = []
            for field in ('cpu', 'p99', 'rate', 'calls'):
                kind = 'trace' if field == 'calls' else tool
                a, c = [samples(cell, kind, name, field) for name in (arm, ref)]
                result.append(screen(a, c) if a and c and field != 'rate' else ratio(a, c))
            print(arm, ref, *result)
        if burst:
            print('per 1k: futex epoll calls moves offers polls')
            for arm in BURST:
                print(arm, *(ratio(samples(cell, 'trace', arm, per(k))) for k in ('futex', 'epoll_pwait')),
                      *(ratio(samples(cell, 'scheduler', arm, per(k))) for k in ('calls', 'moves', 'offers', 'polls')))
    print('http base/trial', *(ratio(samples('http', 'calls', arm, 'calls')) for arm in ('base', 'trial')))
    held = [r for r in rows if r['tool'] == 'held']
    expected = {f'{shape}-{mode}' for shape in ('help', 'help-bare', 'held-forward', 'held-timer', 'held-socket')
                for mode in ('one', 'two', 'half')}
    if any({cell for cell, tool, arm in h if tool == 'held' and arm == 'trial'} != expected for h in hosts) or \
            len(held) != 75 or any(r['lost'] or r['blocks'] != 200 or
                                   (r['cell'].endswith('half') and not r['throttled_us']) for r in held):
        raise ValueError('incomplete held screen')
    for mode in ('two', 'one', 'half'):
        group = [r for r in held if r['cell'].endswith('-' + mode)]
        print(mode, 'max adjusted/raw p99', *(max(r[k] for r in group) for k in ('held_p99_us', 'p99_us')))


if __name__ == '__main__':
    for group in ('sleep-gate', 'sleep-store'):
        path = Path(sys.argv[1])
        if group == 'sleep-store' and not list(path.glob(group + '-*')):
            break
        for arch in ('ubuntu-24.04', 'ubuntu-24.04-arm'):
            report([path / f'{group}-{arch}-{n}' for n in range(1, 6)], group == 'sleep-store')
