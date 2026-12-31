"""Closed-loop sensitivity replay, not a benchmark. See docs/busy-tail.md.

python3 -B perf/busy_tail.py [paid archive]
python3 -B perf/busy_tail.py [paid archive] --shards [shard archive parent] [--depth free archive parent]
"""
import argparse
import csv
import heapq
import random
from collections import defaultdict, deque
from pathlib import Path
from statistics import fmean, median


ARMS = ('start', 'end', 'cap32')


def archive(root, workers):
    files = sorted(root.glob('multicore-arm64-*/spread/*/samples.csv'))
    assert len(files) == 3
    hosts = []
    for path in files:
        rows = defaultdict(dict)
        with path.open() as source:
            for row in csv.DictReader(source):
                if row['cell'] == 'closed, 1,000' and int(row['workers']) == workers:
                    rows[row['runtime'], row['round']][row['metric']] = float(row['value'])
        arm = 'proto-lazy@s1'
        counts = rows[arm, 'counters']
        rounds = [str(i) for i in range(10)]
        for name in ('ritsu', 'tokio', 'proto-lazy', 'proto-lazy@h32', arm):
            assert all(rows[name, i]['counts'] == 1 for i in rounds)
        for key in ('per_second', 'p99_us'):
            ratio = median(rows['proto-lazy@h32', i][key] / rows['proto-lazy', i][key] for i in rounds)
            assert .97 <= ratio <= 1.03
        batch = 1 / counts['batches']
        host = [median(rows[name, i]['p99_us'] for i in rounds) for name in ('ritsu', 'tokio', arm)]
        host += [median(rows[arm, i][key] for i in rounds) for key in ('mean_us', 'p90_us', 'cpu_us')]
        def excess(i):
            a, b = rows[arm, i], rows['ritsu', i]
            return (a['p99_us'] - a['mean_us']) - (b['p99_us'] - b['mean_us'])

        host += [median(rows[arm, i]['mean_us'] - rows['ritsu', i]['mean_us'] for i in rounds),
                 median(excess(i) for i in rounds),
                 batch, counts['shortest'] * batch, counts['longest'] * batch,
                 counts['pushes'], counts['pushed'], counts['moves'], counts['looks'] * 1000 * batch,
                 max(rows[arm, i]['client_busiest'] for i in rounds)]
        hosts.append(host)
        print(path.parent.name, *(round(x, 4) for x in host))
    present, tokio, shortest, *_ = map(median, zip(*hosts))
    return min(present, tokio), shortest


def replay(workers, arm, seed, case='busy'):
    """One outstanding exchange per connection; virtual microseconds throughout."""
    rand = random.Random(seed)
    ids = range(workers)
    queues = [deque() for _ in ids]
    # Queue records: preceding completion, ready, fetch start, return, placement,
    # cumulative driver time at placement. Initial requests have no latency sample.
    for i in range(1000):
        queues[0 if case == 'one' else i % workers].append(None)
    due = [rand.uniform(0, 50) for _ in ids]
    heap = [(0, w, None) for w in ids]
    ready = []
    role_free = 0
    spent = [0.] * workers
    since = [None] * workers
    group_end = [0.] * workers
    cap = {'cap32': 32, 'cap64': 64}.get(arm, 128)
    # Split a single CPU budget. Never recharge the poll for the batch.
    group = .4
    event = .42
    fetch = .18
    fixed = .6
    poll = 4.29 - event - group * .316 - fixed * (.051 if workers == 8 else .035)
    if case == 'flat':
        poll, group, event, fetch, fixed = 4.29, 0, 0, 0, 0
    if case == 'fast':
        poll -= .35
    if case == 'short-role':
        fetch = .11
    client = 25 if case == 'client' else 7
    warm, stop = 10000, 60000
    block = 20000
    attempts = batches = foreign = groups = full = empty = 0
    samples = []
    sizes = []

    def driver(w, now):
        return spent[w] - max(0, group_end[w] - now) + (0 if since[w] is None else now - since[w])

    while heap:
        t, w, delivery = heapq.heappop(heap)
        if t >= stop:
            break
        # A fluid half CPU each for two runnable workers sharing a core.
        scale = 2 if case == 'share' and w < 2 else 1
        if delivery is not None:
            start, returned, tasks = delivery
            spent[w] += t - start
            since[w] = None
            destinations = set()
            for at, sent in tasks:
                v = min(ids, key=lambda v: (len(queues[v]), (v - w) % workers))
                queues[v].append((sent, at, start, returned, t, driver(v, t)))
                if v != w:
                    destinations.add(v)
                    foreign += t >= warm
            if t >= warm:
                groups += len(destinations)
            # Charge group locks to the winner after the placement snapshot.
            cost = scale * group * len(destinations)
            spent[w] += cost
            t += cost
            group_end[w] = t
            if arm == 'end':
                due[w] = t + 50
        elif t >= due[w] or not queues[w]:
            attempts += t >= warm
            due[w] = t + 50
            if t >= role_free:
                tasks = []
                while ready and ready[0][0] <= t and len(tasks) < cap:
                    tasks.append(heapq.heappop(ready))
                n = len(tasks)
                role_free = t + scale * (fixed + fetch * n)
                since[w] = t
                if t >= warm:
                    batches += 1
                    full += n == cap
                    sizes.append(n)
                heapq.heappush(heap, (t + scale * (fixed + event * n), w, (t, role_free, tasks)))
                continue
        if not queues[w]:
            # Only a startup approximation. Report any dry worker in the window.
            empty += t >= warm
            victim = max(queues, key=len)
            for _ in range(min(32, (len(victim) + 1) // 2)):
                item = victim.popleft()
                if item is not None:
                    item = (*item[:5], driver(w, t))
                queues[w].append(item)
            if not queues[w]:
                heapq.heappush(heap, (t + 1, w, None))
                continue
        item = queues[w].popleft()
        duration = scale * poll * rand.uniform(.8, 1.2)
        if case == 'unequal' and rand.randrange(2000) == 0:
            duration += rand.uniform(1000, 5000)
        if case == 'block' and w == 0 and t >= block:
            duration += 2000
            block += 10000
        end = t + duration
        if item is not None and warm <= item[0] and end < stop:
            sent, at, start, returned, placed, prior = item
            batch = spent[w] - prior
            samples.append((end - sent, at - sent, start - at, returned - start,
                            placed - returned, batch, t - placed - batch, duration))
        heapq.heappush(ready, (end + client * rand.uniform(.5, 1.5), end))
        heapq.heappush(heap, (end, w, None))

    samples.sort()
    n = len(samples)
    assert n > 1000 and all(abs(row[0] - sum(row[1:])) < 1e-6 for row in samples)
    tail = samples[int(.989 * n):int(.991 * n)]
    return [samples[int(p * n)][0] for p in (.5, .9, .99, .999)] + [
        fmean(sizes), 1 - batches / attempts, full / batches, groups / sum(sizes),
        foreign / sum(sizes), empty, *map(fmean, zip(*samples)), *map(fmean, zip(*tail))]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('paid', nargs='?', type=Path)
    parser.add_argument('--shards', nargs='?', type=Path, const=True)
    parser.add_argument('--depth', type=Path, help='same-depth artifacts in x64/ and arm64/')
    options = parser.parse_args()
    if options.depth and options.shards is None:
        parser.error('--depth requires --shards')
    refs = {}
    for workers in (8, 12):
        if options.paid:
            print('host present tokio shortest mean p90 CPU paired-mean-gap paired-spread-gap replies/batch min max groups pushed moves patrol-us/batch client')
            reference, measured = archive(options.paid, workers)
        else:
            reference, measured = {8: (515.1, 757.75), 12: (347.1, 552.95)}[workers]
        refs[workers] = reference
        if options.shards is not None:
            rows = [replay(workers, 'start', seed) for seed in (1, 2, 3)]
            p99 = median(row[2] for row in rows)
            error = p99 / measured - 1
            print(f'{workers} shared control: model {p99:.1f}, archived {measured:.1f} us ({error:+.1%})', flush=True)
            assert abs(error) <= .10 and not any(row[9] for row in rows), 'do not use predictions'
            continue
        print('p99 reference, shortest, parity ceiling:', reference, measured, round(1.03 * reference, 3))
        print('W case arm p50 p90 p99 p999 size missed full groups foreign dry | all / near p99: total client ready fetch publish other-batches other-wait poll')
        for case in ('busy', 'flat', 'short-role', 'client', 'fast', 'one', 'unequal', 'block', 'share'):
            for arm in ARMS:
                if case in ('flat', 'short-role', 'client') and arm != 'start':
                    continue
                rows = [replay(workers, arm, seed, case) for seed in (1, 2, 3)]
                result = list(map(median, zip(*rows)))
                # A median of zero can hide a dry worker in one seed.
                result[9] = max(row[9] for row in rows)
                print(workers, case, arm, *(round(x, 3) for x in result[:10]),
                      *(round(x, 1) for x in result[10:] if case == 'busy'),
                      'p99 range', *(round(f(row[2] for row in rows)) for f in (min, max)), flush=True)
                if case == 'busy' and arm == 'start':
                    assert not any(row[9] for row in rows), 'dry worker: outside busy model'
                    error = result[2] / measured - 1
                    print(f'control error {error:+.1%}')
                    assert abs(error) <= .10, 'do not use predictions'
                elif result[9]:
                    print('REJECT: dry worker, no busy prediction')
                elif case == 'busy':
                    print(f'distance from parity ceiling {result[2] - 1.03 * reference:+.1f} us')
        # Check whether doubling the cap avoids the empty-queue counterexample.
        for seed in (1, 2, 3):
            row = replay(workers, 'cap64', seed)
            print(workers, 'cap64 stress', seed, 'full', round(row[6], 3), 'dry', row[9])
    if options.shards is not None:
        from busy_tail_shards import screen

        screen(refs, None if options.shards is True else options.shards, options.depth)


if __name__ == '__main__':
    main()
