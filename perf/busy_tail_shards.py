"""Per-worker queue arm of busy_tail.py. Virtual microseconds, not timing."""
import csv
import heapq
import random
import re
from collections import defaultdict, deque
from functools import cache
from pathlib import Path
from statistics import fmean, median


SEEDS = (1, 2, 3)
SHARD_HOLD = 100
PREVIOUS = 'proto-lazy+9969686a'
WORKLOADS = ('closed-1000-64', 'closed-5000-64', 'single-5000-64', 'single-5000')
FIXTURE = Path(__file__).with_name('busy-tail-shards.csv')


def historical(root):
    """One row per host and cell; values are medians of matched ratios."""
    for arch, run in (('x64', '52438932340'), ('arm64', '52453911151')):
        paths = sorted((root / run).glob('*/any.csv'))
        assert len(paths) == 3, run
        for host, path in enumerate(paths, 1):
            data = defaultdict(dict)
            with path.open(newline='') as source:
                for r in csv.DictReader(source):
                    data[r['scenario'], r['runtime'], r['round']][r['metric']] = float(r['value'])
            for cell in WORKLOADS:
                arms = ('proto-lazy', PREVIOUS, PREVIOUS + '@h32', 'ritsu', 'tokio')
                pairs = [[data[cell, arm, str(i)] for arm in arms] for i in range(5)]
                closed = cell.startswith('closed')
                assert all(r['per_second'] > 0 for pair in pairs for r in pair)
                # Tokio was too client-limited for the closed cells. It is not
                # needed to qualify the shard/shared calibration.
                pairs = [p for p in pairs if not closed or all(r['client_busiest'] <= .9 for r in p[:4])]
                if not pairs:
                    yield [arch, host, cell, 0, *([''] * 10)]
                    continue

                def paired(j, k, key):
                    return median(p[j][key] / p[k][key] for p in pairs)

                yield [arch, host, cell, len(pairs), *[round(x, 6) for x in (
                    paired(2, 1, 'cpu_us'), paired(2, 1, 'p99_us'), paired(0, 1, 'cpu_us'),
                    median(p[0]['cpu_us'] for p in pairs), median(p[0]['p99_us'] / p[0]['mean_us'] for p in pairs),
                    paired(0, 3, 'cpu_us'), paired(0, 4, 'cpu_us'),
                    median(p[3]['cpu_us'] for p in pairs), median(p[4]['cpu_us'] for p in pairs),
                    median(p[0]['p99_us'] for p in pairs))]]


def early_shards(root):
    paths = sorted((root / '52393059726').glob('*/events.csv'))
    assert len(paths) == 6
    for path in paths:
        data = defaultdict(dict)
        with path.open(newline='') as source:
            for r in csv.DictReader(source):
                if r['scenario'] == 'closed-1000-64':
                    data[r['runtime'], r['round']][r['metric']] = float(r['value'])
        pairs = [[data[arm, str(i)] for arm in ('ritsu', 'tokio', 'proto-lazy@a0', 'proto-lazy@a4')]
                 for i in range(5)]
        ref = min((0, 1), key=lambda j: median(p[j]['p99_us'] for p in pairs))
        shared, shard = (median(p[j]['p99_us'] / p[ref]['p99_us'] for p in pairs) for j in (2, 3))
        peak = max(p[3]['client_busiest'] for p in pairs)
        assert peak > .9, 'revisit early shard calibration eligibility'
        print(f'early {path.parent.name}: paired shared/reference {shared:.3f}, '
              f'shard/reference {shard:.3f}, shard peak {peak:.3f} (excluded)')


def simulate(workers, seed, budget, connections=1000, case='busy'):
    """One in-flight exchange per socket, as in the shared control.

    A parked worker waits on its own queue; a busy one gets a 50 us check.
    Only the lookout has a cross-worker event fetch. Each socket's owner
    stays fixed even after a steal. Time in the client is in the sample.
    """
    rng = random.Random(seed)
    local = [deque() for _ in range(workers)]
    ready = [deque() for _ in range(workers)]
    timers = []
    turns = [0] * workers
    due = [rng.uniform(0, 50) for _ in local]
    awake = [False] * workers
    warm, stop = 10000, 60000
    stopped = case in ('stopped', 'repeated')
    next_stop, blocked_until = warm + rng.uniform(0, 10000), 0
    sample, notice = [], []
    completed = set()
    replies, moves = 0, 0
    last_turn, fast, confirming = None, 0, False
    arrival, publish, rescue_publish, service, after_fetch, check = range(6)

    def schedule(t, kind, value=0, payload=None):
        heapq.heappush(timers, (t, kind, value, payload))

    def wake(t, w):
        if not awake[w]:
            awake[w] = True
            schedule(t, service, w)

    def collect(t, w, rescue=False):
        batch = tuple(ready[w].popleft() for _ in range(min(128, len(ready[w]))))
        end = t + .6 + .42 * len(batch)
        schedule(end, rescue_publish if rescue else publish, w, batch)
        if not rescue:
            schedule(end, after_fetch, w)

    def help_stopped(t):
        nonlocal moves
        for _ in range(min(32, (len(local[0]) + 1) // 2)):
            v = min(range(1, workers), key=lambda v: len(local[v]))
            local[v].append(local[0].popleft())
            wake(t, v)
            moves += 1

    for i in range(connections):
        # A single acceptor can skew startup work but registration still rotates.
        local[0 if case == 'one' else i % workers].append((i, -1, -1, 0))
    for w in range(workers):
        wake(0, w)
    if stopped:
        schedule(rng.uniform(0, 10000), check)
    while timers:
        t, kind, item, prior = heapq.heappop(timers)
        if t >= stop:
            break
        if kind == arrival:
            w = item % workers
            ready[w].append((item, prior, t))
            wake(t, w)
        elif kind in (publish, rescue_publish):
            for record in prior:
                local[item].append((*record, t))
                if kind == rescue_publish and record[2] >= warm:
                    notice.append(t - record[2])
            if kind == rescue_publish and t < blocked_until:
                help_stopped(t)
        elif kind == check:
            changed = turns[0] != last_turn
            found = not changed and t < blocked_until and bool(ready[0] or local[0])
            if found:
                collect(t, 0, rescue=True)
                help_stopped(t)
            fast = SHARD_HOLD if found else max(0, fast - 1)
            confirming = not found and changed and fast == 0 and not confirming
            last_turn = turns[0]
            schedule(t + (1000 if fast or confirming else 10000), check)
        else:
            w = item
            if stopped and w == 0 and t >= next_stop:
                duration = 2000 if case == 'repeated' else stop
                blocked_until = t + duration
                next_stop = blocked_until + 8000
                schedule(blocked_until, service, w)
                continue
            if kind == service and (t >= due[w] or not local[w]):
                due[w] = t + 50
                if ready[w] or local[w]:
                    collect(t, w)
                    continue
            if not local[w]:
                victim = max(local, key=len)
                count = min(32, (len(victim) + 1) // 2)
                for _ in range(count):
                    local[w].append(victim.popleft())
                moves += count
            if not local[w]:
                awake[w] = False
                continue
            i, sent, at, published = local[w].popleft()
            # At saturation roughly 11 events per local 50-us fetch. Charge
            # only the remaining CPU budget to the poll; no foreign groups.
            end = t + (budget - .42 - .6 / 11) * rng.uniform(.8, 1.2)
            turns[w] += 1
            if warm <= end < stop:
                replies += 1
                completed.add(i)
                if sent >= warm:
                    assert sent <= at <= published <= t < end
                    sample.append(end - sent)
            schedule(end, service, w)
            schedule(end + rng.uniform(3.5, 10.5), arrival, i, end)
    assert len(completed) == connections and len(sample) > 1000 and replies >= len(sample)
    if case == 'stopped':
        assert notice and turns[0] and moves and max(notice) < 20000
    else:
        assert not notice or case == 'repeated'
    sample.sort()
    return sample[int(.99 * len(sample))], fmean(sample), replies * 1e6 / (stop - warm), max(notice, default=0), moves


@cache
def runs(workers, budget, connections=1000, case='busy'):
    p99, mean, rate, notice, moves = zip(*(simulate(workers, seed, budget, connections, case) for seed in SEEDS))
    return median(p99), median(mean), median(rate), max(notice), median(moves)


def free_depth(root):
    """Require both depths and all three hosts per architecture, no fallback."""
    arms = ('ritsu', 'tokio', 'proto-lazy', 'proto-lazy-adaptive',
            'proto-lazy-adaptive@w2', 'proto-lazy-shards')
    keys = ('cpu_us', 'p99_us', 'per_second')
    rows, passes, revision = [], True, None
    for arch, machine in (('x64', 'x86_64'), ('arm64', 'aarch64')):
        paths = [root / arch / f'baseline-any-{host}' / 'any.csv' for host in range(1, 4)]
        if not all(path.is_file() for path in paths):
            raise ValueError(f'{arch}: need all three same-depth artifacts')
        for host, path in enumerate(paths, 1):
            env = path.with_name('environment.txt')
            lines = env.read_text().splitlines() if env.is_file() else []
            if (not lines or not re.fullmatch(r'[0-9a-f]{40}(?:[0-9a-f]{24})?', lines[0])
                    or 'release: 1.101.0' not in lines or f'host: {machine}-unknown-linux-gnu' not in lines):
                raise ValueError(f'{arch} host {host}: need checkout and stable 1.101.0 host metadata')
            if revision is not None and lines[0] != revision:
                raise ValueError(f'{arch} host {host}: checkout {lines[0]} differs from {revision}')
            revision = lines[0]
        for workers, count in ((8, 250), (12, 166)):
            cell = f'closed-{count}-64'
            hosts = []
            for host, path in enumerate(paths, 1):
                data = defaultdict(dict)
                with path.open(newline='') as source:
                    for r in csv.DictReader(source):
                        if r['scenario'] == cell:
                            metrics = data[r['runtime'], int(r['round'])]
                            if r['metric'] in metrics:
                                raise ValueError(f'{arch} {cell} host {host}: repeated {r["runtime"]} '
                                                 f'round {r["round"]} metric {r["metric"]}')
                            metrics[r['metric']] = float(r['value'])
                pairs = [p for i in range(8) if all((r := data[a, i]).get('counts') == 1
                         and 0 < r['client_busiest'] < .90 and r['busy_workers'] >= 1.8
                         and r['fewest_of_a_connection'] > 0
                         and all(0 < r[k] < float('inf') for k in (*keys, 'mean_us')) for a in arms)
                         for p in [{a: data[a, i] for a in arms}]]
                if len(pairs) < 3:
                    raise ValueError(f'{arch} {cell} host {host}: only {len(pairs)} valid common rounds')

                def ratio(a, b, key):
                    return median(p[a][key] / p[b][key] for p in pairs)

                _, _, shared, adaptive, repeat, joined = arms
                duplicates = [ratio(repeat, adaptive, key) for key in keys]
                if not all(.97 <= x <= 1.03 for x in duplicates):
                    raise ValueError(f'{arch} {cell} host {host}: duplicate outside the 3% band: {duplicates}')
                hosts.append(pairs)
                rows.append(dict(arch=arch, host=host, cell=cell, target=workers, pairs=len(pairs),
                                 equal_cpu=duplicates[0], equal_p99=duplicates[1],
                                 shard_shared_cpu=ratio(joined, shared, 'cpu_us'),
                                 shard_cpu=median(p[joined]['cpu_us'] for p in pairs),
                                 spread=median(p[joined]['p99_us'] / p[joined]['mean_us'] for p in pairs)))
            for key in keys:
                best = max if key == 'per_second' else min
                ref = best(arms[:2], key=lambda a: median(median(p[a][key] for p in pairs) for pairs in hosts))
                ratios = [median(p[joined][key] / p[ref][key] for p in pairs) for pairs in hosts]
                mid = median(ratios)
                passes &= mid >= .98 if key == 'per_second' else mid <= 1.03
                print(f'{arch} {cell} {key}: join/{ref} host ratios {ratios}, median {mid:.3f}')
    print(f'Same-depth artifacts use checkout {revision} on both architectures')
    return rows, passes


def predict(workers, reference, rows, arch, matched=False):
    print(f'{arch} {workers} workers; historical reference {reference:.1f} us')
    predictions = []
    for row in rows:
        if row['arch'] != arch or not row['cell'].startswith('closed') or int(row['pairs']) < 3:
            continue
        if matched and row['target'] != workers:
            continue
        if not all(.97 <= float(row[key]) <= 1.03 for key in ('equal_cpu', 'equal_p99')):
            continue
        factor, cpu, spread = (float(row[key]) for key in ('shard_shared_cpu', 'shard_cpu', 'spread'))
        count = int(row['cell'].split('-')[1])
        p99, mean, *_ = runs(2, cpu, count)
        residual = spread / (p99 / mean)
        budget = 4.29 * factor
        raw, _, rate, *_ = runs(workers, budget)
        predicted = raw * residual
        if matched:
            best_watch = predicted  # The joined samples already pay for the joined lookout.
        else:
            # Give away 6 us per old 400-us watch return removed, normalizing by reply rate.
            old_rate = 2e6 / cpu
            credit = 4.29 / cpu * (2500 / old_rate - 100 / rate) * 6
            best_watch = runs(workers, budget - credit)[0] * residual
        watch = '' if matched else f', generous watch credit {best_watch:.1f}'
        print(f"  host {row['host']} {count} conns {row['pairs']} pairs: CPU ratio {factor:.4f}, "
              f"spread {spread:.4f}, raw 2w {p99 / mean:.4f}, residual {residual:.4f}; "
              f"raw {raw:.1f}, calibrated {predicted:.1f}{watch} us")
        predictions.append((count, predicted, budget, raw, best_watch))
    assert predictions, arch
    count = min(row[0] for row in predictions)
    defaults = [row[1:] for row in predictions if row[0] == count]
    p99, budget, raw, credit = map(median, zip(*defaults))
    watch = '' if matched else f', generous watch credit {credit:.1f}'
    print(f'  selected {count} conns: p99 {p99:.1f}, balanced/raw {raw:.1f}{watch} us')
    for case in ('one', 'repeated', 'stopped'):
        p99_stress, mean, rate, notice, moves = runs(workers, budget, case=case)
        delivery = f'worst rescued edge {notice:.1f} us' if notice else 'no rescued edges sampled'
        print(f'  {case}: raw p99 {p99_stress:.1f}, mean {mean:.1f} us, {rate:g} replies/s, '
              f'{moves:g} moves, {delivery}')
    return p99


def screen(reference, shard_root=None, depth=None):
    with FIXTURE.open(newline='') as source:
        rows = list(csv.DictReader(source))
    if shard_root:
        reread = [[str(x) for x in r] for r in historical(shard_root)]
        assert [list(r.values()) for r in rows] == reread, 'shard calibration fixture differs'
        print('two-worker shard fixture verified against six Actions artifacts')
        early_shards(shard_root)
    limits = {8: 530, 12: 357}
    calibrated, depth_passes = rows, False
    if depth is not None:
        try:
            calibrated, depth_passes = free_depth(depth)
        except (OSError, ValueError, KeyError) as error:
            raise SystemExit(f'UNQUALIFIED: {error}; no paid run') from error
    passed = True
    for workers in (8, 12):
        for arch in ('x64', 'arm64'):
            p99 = predict(workers, reference[workers], calibrated, arch, depth is not None)
            if arch == 'arm64':
                passed &= p99 <= limits[workers]
        for cell in WORKLOADS[2:]:
            for arch in ('x64', 'arm64'):
                light = [r for r in rows if r['arch'] == arch and r['cell'] == cell
                         and .97 <= float(r['equal_cpu']) <= 1.03]
                ref = min(('ritsu', 'tokio'), key=lambda name: median(float(r[name + '_cpu']) for r in light))
                ratio = median(float(r['shard_' + ref + '_cpu']) for r in light)
                p99 = median(float(r['shard_p99']) for r in light)
                saving = {'x64': .183, 'arm64': .087}[arch]
                # An optimistic work budget, not a tail or a confidence interval.
                decay = (100 / 5000) / {'x64': .485, 'arm64': .493}[arch]
                low = ratio * (1 - saving * (1 - decay))
                print(f'  {workers} {arch} {cell}: {low:.3f}–{ratio:.3f} CPU/{ref}, '
                      f'about {p99:.1f} us if the two-worker owner-wake tail carries over (diagnostic)')
    if depth is None:
        print('OPEN FOR FREE SCREEN: historical replay ' + ('reaches' if passed else 'misses')
              + ' the busy gates; same-depth calibration absent, no paid run')
    elif not (passed and depth_passes):
        print('NO PAID RUN: same-depth screen or recalibrated busy projection misses a limit')
    else:
        print('Depth screen and replay pass; light, service and joined verification gates still required')
