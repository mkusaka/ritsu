"""Counterfactual on request-linked one-CPU traces, not a scheduler measurement."""
import argparse
from bisect import bisect_left
from pathlib import Path

from quota_trace import analyze, percentile


def replay(rows, computes, **_schedule):
    ends = sorted(ns for ns, _, _, kind in computes if kind == 'E')
    if not ends:
        raise ValueError('no recorded compute boundaries')
    measured, local, remote = [], [], []
    won = 0
    for latency, off, service, after, queue, unmatched, rest, waker, _, lag, ready, *_ in rows.values():
        assert latency == off + service + after + queue + unmatched + rest + lag
        measured.append(latency)
        i = bisect_left(ends, ready)
        if waker is not None and i < len(ends) and ends[i] - ready < off:
            # Charge the entire measured service and queue residuals again.
            # A nonlocal poll also pays the old post-wake CPU wait.
            won += 1
            remote.append(latency - off + ends[i] - ready)
            local.append(remote[-1] - after)
        else:
            local.append(latency)
            remote.append(latency)
    assert all(0 <= a <= b <= c for a, b, c in zip(local, remote, measured))
    return won, measured, remote, local


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('trace', type=Path, nargs='+')
    parser.add_argument('--expected', type=int, default=40000)
    args = parser.parse_args()
    for path in args.trace:
        won, *arms = analyze(path, args.expected, replay=replay)
        print(f'{path.name}: earlier scan {won}/{len(arms[0])}, p99 / p99.9 us')
        for label, values in zip(('recorded', 'scan', 'scan + local'), arms):
            print(f'{label}: {percentile(values, .99)/1000:.2f} / {percentile(values, .999)/1000:.2f}')


if __name__ == '__main__':
    main()
