"""Replay a kernel handoff after compute, not a new queue or a Linux simulation."""
import argparse
from bisect import bisect_left
from collections import Counter, defaultdict
import json
from pathlib import Path
import re

from quota_trace import Failure, Intervals, analyze, percentile


def shorten(rows, saved):
    """Only discount overlap with a measured wait, including late arrivals in a batch."""
    intervals = {tid: Intervals(spans) for tid, spans in saved.items()}
    empty = Intervals([])
    result = []
    for latency, pre, service, post, queue, _, _, waker, poller, _, ready, *_ in rows.values():
        discount = 0
        if waker is not None:
            wake = ready + pre + service
            poll = wake + post + queue
            before = intervals.get(waker, empty).between(ready, wake)
            after = intervals.get(poller, empty).between(wake, poll)
            assert 0 <= before <= pre and 0 <= after <= post
            discount = before + after
        result.append(latency - discount)
    return result


def pair(values, p=.5, q=.99):
    if not values:
        return '-'
    return '/'.join(f'{percentile(values, x) / 1000:.2f}' for x in (p, q))


def replay(rows, computes, *, switches, sleeps, threads, returns, first, last):
    turns = sorted((ns, tid) for ns, _, tid, kind in computes if kind == 'E' and first <= ns <= last)
    if not turns:
        raise Failure('no compute ends in client window')
    ends = [ns for ns, _ in turns]
    counts = Counter(tid for _, tid in turns)
    migrations = sum(a[1] != b[1] for a, b in zip(turns, turns[1:]))
    print(f'joined={len(rows)} compute ends={len(ends)} changes of worker={migrations}')
    polls = Counter(row[8] for row in rows.values())
    notices = Counter(row[7] for row in rows.values())
    slices, blocked, instant, boundary = (defaultdict(list) for _ in range(4))
    workers = counts.keys() | polls.keys()
    runnable, near_end, near_ms = Counter(), Counter(), Counter()
    events, calls = Counter(), Counter()
    for ns, tid, value in returns:
        if first <= ns <= last:
            calls[tid] += 1
            events[tid] += max(0, value)
    for (start, _, tid, _), (end, _, peer, state) in zip(switches, switches[1:]):
        if first <= start and end <= last:
            slices[tid].append(end - start)
            near_ms[tid] += start % 1_000_000 < 50_000
            runnable[tid] += state in (0, 256)
            i = bisect_left(ends, end) - 1
            if peer in workers and i >= 0 and max(start, end - 10_000) <= ends[i] and turns[i][1] == tid:
                near_end[tid] += 1
    for tid, start, wake, run in sleeps:
        if tid not in workers or start < first or run > last:
            continue
        blocked[tid].append(wake - start)
        instant[tid].append((wake, run))
        i = bisect_left(ends, wake)
        if i < len(ends) and ends[i] < run:
            boundary[tid].append((ends[i], run))
    print(f'  other read wakes={sum(n for tid, n in notices.items() if tid and tid not in workers)}')
    for tid in sorted(workers):
        delays = [b - a for a, b in instant[tid]]
        print(f'  {threads[str(tid)]["name"]} {tid}: compute/wake/poll={counts[tid]}/{notices[tid]}/{polls[tid]} '
              f'epoll calls/events={calls[tid]}/{events[tid]} peer switches <=10us from end={near_end[tid]} '
              f'slices={len(slices[tid])} near ms={near_ms[tid]} runnable exits={runnable[tid]} us={pair(slices[tid])} '
              f'sleeps={len(delays)} us={pair(blocked[tid])} wake-run us={pair(delays)} '
              f'<=10us={sum(d <= 10000 for d in delays)} crossed end={len(boundary[tid])} '
              f'end-run us={pair([b - a for a, b in boundary[tid]])}')
    arms = {'recorded': [r[0] for r in rows.values()], 'boundary': shorten(rows, boundary),
            'instant': shorten(rows, instant), 'no runnable wait': [r[0] - r[1] - r[3] for r in rows.values()],
            'outside only': [r[6] for r in rows.values()]}
    for name, values in arms.items():
        print(f'  {name} p99/p99.9 us={pair(values, .99, .999)}')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('trace', type=Path, nargs='+')
    parser.add_argument('--expected', type=int, default=40000)
    args = parser.parse_args()
    for path in args.trace:
        print(path.parent.name, path.name)
        if re.search(r'\blost\b|\bdropped\b', (path / 'kernel.err').read_text(), re.I):
            raise Failure('incomplete kernel trace')
        if (path / 'untraced.json').exists() and (path / 'traced.json').exists():
            control, traced = [json.loads((path / f'{stage}.json').read_text()) for stage in ('untraced', 'traced')]
            print(f'  p99 traced/control={traced["p99_us"] / control["p99_us"]:.3f}')
        else:
            print('  no paired calibration')
        analyze(path, args.expected, replay=replay)
