"""Linux counter readers for the matched replacement burst diagnosis."""
import os
from pathlib import Path
import re

from defaults import Failure


PMU = ('cycles:u', 'cycles:k', 'instructions:u', 'instructions:k')
SOFTWARE = ('context-switches', 'cpu-migrations')


def perf_values(text, events):
    values = {}
    for line in text.splitlines():
        fields = line.split(',')
        if len(fields) < 5 or fields[2] not in events:
            continue
        value, _, event, _, running = fields[:5]
        if value.strip().isdecimal() and running.strip() == '100.00':
            values[event] = int(value)
    return values


def futex_wakes(files):
    """A kernel return of zero means no waiter, not a worker finding no task."""
    if not files:
        raise Failure('missing per-thread futex traces')
    counts = dict(futex_wakes=0, futex_wake_zero=0, futex_wake_errors=0)
    for file in files:
        for line in file.read_text().splitlines():
            if not re.match(r'futex\([^,]+, FUTEX_WAKE(?:[|_,])', line):
                continue
            result = re.search(r'\)\s+= (-?\d+)\b', line)
            if not result:
                raise Failure('futex wake without a recorded return')
            code = int(result[1])
            counts['futex_wakes'] += 1
            counts['futex_wake_zero'] += code == 0
            counts['futex_wake_errors'] += code < 0
    return counts


def threads(pid):
    snapshots = {}
    for task in Path(f'/proc/{pid}/task').iterdir():
        stat = (task / 'stat').read_text()
        name, _, rest = stat.rpartition(')')
        fields = rest.split()
        snapshots[task.name] = dict(
            name=name.partition('(')[2], start=int(fields[19]),
            user_ticks=int(fields[11]), kernel_ticks=int(fields[12]),
            cpu_ns=int((task / 'schedstat').read_text().split()[0]),
        )
    return snapshots


def idle_usage(cpus):
    values = {}
    for cpu in cpus:
        paths = list(Path(f'/sys/devices/system/cpu/cpu{cpu}/cpuidle').glob('state*/usage'))
        if not paths:
            return {}
        values.update({f'{cpu}/{path.parent.name}': int(path.read_text()) for path in paths})
    return values


def thread_deltas(before, after, idle_before, idle_after):
    if not before or before.keys() != after.keys():
        raise Failure('thread set changed during CPU accounting')
    deltas = {}
    for tid, end in after.items():
        start = before[tid]
        if (start['start'], start['name']) != (end['start'], end['name']):
            raise Failure('thread identity changed during CPU accounting')
        deltas[tid] = {key: end[key] - start[key] for key in ('user_ticks', 'kernel_ticks', 'cpu_ns')}
    if any(delta < 0 for thread in deltas.values() for delta in thread.values()):
        raise Failure('thread accounting went backwards')
    totals = {key: sum(thread[key] for thread in deltas.values()) for key in next(iter(deltas.values()))}
    totals['clock_ticks_per_second'] = os.sysconf('SC_CLK_TCK')
    if idle_before and idle_before.keys() == idle_after.keys():
        exits = [end - idle_before[key] for key, end in idle_after.items()]
        if all(value >= 0 for value in exits):
            totals['cpu_idle_exits'] = sum(exits)
    return totals, deltas
