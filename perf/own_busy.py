"""Replay the two joined screens at 774c1042. See docs/own-busy.md for assumptions."""
import csv
import sys
from collections import defaultdict
from math import isfinite
from pathlib import Path
from statistics import median


L, A, C = 'proto-lazy', 'proto-lazy-adaptive', 'proto-lazy-shards'
D = A + '@w2'
BUSY, MIXED = 'busy-worker', 'blocked-worker'
FIRST, SERIES = MIXED + '-first', MIXED + '-series'
EVEN, SINGLE = 'even-paced', 'single-5000-64'
P99, CPU, RATE = 'p99_us', 'cpu_us', 'per_second'
ROUNDS = range(8)


def read(folder, machine):
    env = (folder / 'environment.txt').read_text().splitlines()
    if not (env[0] == '774c10422feaf5950ec514bc503abe1ac55c0cd7edcce3a34885bd0f44425b7c'
            and 'release: 1.101.0' in env and f'host: {machine}-unknown-linux-gnu' in env):
        raise ValueError(f'wrong screen: {folder}')
    cells = defaultdict(lambda: defaultdict(dict))
    with (folder / 'any.csv').open(newline='') as source:
        for r in csv.DictReader(source):
            row = cells[r['scenario']][int(r['round']), r['runtime']]
            key, value = r['metric'], float(r['value'])
            if key in row or not isfinite(value):
                raise ValueError(f'bad metric: {r}')
            row[key] = value
    for scene in (BUSY, MIXED, SINGLE, EVEN):
        for row in (cells[scene][i, a] for i in ROUNDS for a in (L, A, D, C, 'ritsu', 'tokio')):
            if not (4950 <= row[RATE] <= 5050 and row[CPU] > 0 and row[P99] > 0):
                raise ValueError(f'bad load: {folder} {scene}')
    for scene in (FIRST, SERIES):
        for a in (L, A, C):
            marks = cells[scene][0, a]
            patrol, call = marks['patrol_fraction'], marks['call_fraction']
            found, other = (patrol, call) if a == L else (call, patrol)
            if not (0.98 <= found <= 1 and 0 <= other <= .02):
                raise ValueError(f'bad attribution: {folder} {scene} {a}')
            for i in ROUNDS:
                row = cells[scene][i, a]
                if not 0 < row['p50_us'] <= row[P99] <= row['p999_us']:
                    raise ValueError(f'bad probe: {folder} {scene} {a}')
    return cells


def ratio(cell, a=C, b=A, metric=P99, rounds=ROUNDS):
    return median(cell[i, a][metric] / cell[i, b][metric] for i in rounds)


def stable(cell, rounds=ROUNDS, keys=(CPU,)):
    return all(.97 <= ratio(cell, D, A, k, rounds) <= 1.03 for k in keys)


def anchor(peers, scene, arm, metric):
    return median(median(h[scene][i, arm][metric] for i in ROUNDS)
                  for h in peers if stable(h[scene]))


def residual(exposed):
    # Zero mass 1-f, otherwise uniform to the next 100 us yield.
    return 100 * (1 - .01 / exposed) if exposed > .01 else 0


def predict(h, peers, extra_looks, coverage=0):
    floor = anchor(peers, EVEN, C, P99)
    price = anchor(peers, SINGLE, A, CPU)
    # Grant a perfect handover adaptive latency and zero extra CPU. Partial
    # coverage gets proportional CPU credit even if finds keep the hold hot.
    wait = residual(.5 * (1 - coverage))
    busy = median(max(floor, h[BUSY][i, A]['p90_us'] + wait) / h[BUSY][i, A][P99]
                  for i in ROUNDS) if wait else 1.
    series = median((2 * h[FIRST][i, L][P99] + h[SERIES][i, L]['p50_us']) / h[SERIES][i, L][P99]
                    for i in ROUNDS)
    mixed = median(1 + (1 - coverage) * extra_looks * price / h[MIXED][i, A][CPU] for i in ROUNDS)
    return busy, series, mixed


def depth(cell):
    def usable(row):
        return (row['counts'] == 1 and 0 < row['client_busiest'] < .90
                and row['busy_workers'] >= 1.8 and row['fewest_of_a_connection'] > 0
                and all(row[k] > 0 for k in (CPU, P99, RATE, 'mean_us')))

    arms = ('ritsu', 'tokio', L, A, D, C)
    valid = [i for i in ROUNDS if all(usable(cell[i, a]) for a in arms)]
    status = f'{len(valid)} pairs'
    if len(valid) >= 3:
        keys = CPU, P99, RATE
        if stable(cell, valid, keys):
            for ref in (C, 'tokio'):
                status += f' A/{ref} CPU,p99,rate ' + fmt(ratio(cell, A, ref, k, valid) for k in keys)
        else:
            status += ' duplicate rejected'
    return status + f'; raw A/C p99 {ratio(cell, A, C):.3f}'


def fmt(values):
    return '/'.join(f'{x:.3f}' for x in values)


def replay(root, machine, extra_looks):
    hosts = [read(root / f'baseline-any-{i}', machine) for i in range(1, 4)]
    print(machine, 'busy, series, mixed; predictions vs observations')
    predicted, actual = [], []
    for j, h in enumerate(hosts):
        if not all(stable(h[s]) for s in (BUSY, MIXED)):
            raise ValueError('unstable traffic control')
        pred = predict(h, hosts[:j] + hosts[j + 1:], extra_looks)
        obs = ratio(h[BUSY]), ratio(h[SERIES], C, L), ratio(h[MIXED], C, A, CPU)
        print(j + 1, fmt(pred), 'vs', fmt(obs))
        predicted.append(pred)
        actual.append(obs)
        assert all(abs(p / o - 1) <= .20 for p, o in zip(pred, obs))
    mid = tuple(map(median, zip(*predicted)))
    measured = tuple(map(median, zip(*actual)))
    print('medians', fmt(mid), 'vs', fmt(measured))
    assert all(abs(p / o - 1) <= .10 for p, o in zip(mid, measured))
    assert (mid[0] > 1.03) == (measured[0] > 1.03) == (machine == 'x86_64')
    return hosts, machine, extra_looks


def alternatives(hosts, machine, extra_looks):
    print(machine, 'busy, series, mixed; conditional on unchanged child service')
    for policy, coverage in [('placement before noise', 0), ('90% handover', .9), ('ideal parent', 1)]:
        rows = [predict(h, hosts[:j] + hosts[j + 1:], extra_looks, coverage) for j, h in enumerate(hosts)]
        print(policy, fmt(map(median, zip(*rows))))
    print('shared through four workers', fmt((1, median(ratio(h[SERIES], A, L) for h in hosts), 1)))
    for j, h in enumerate(hosts, 1):
        s = h[SERIES]
        print(j, 'series A/L', round(ratio(s, A, L), 3), 'C first us', median(h[FIRST][i, C][P99] for i in ROUNDS))
        for a in (A, C):
            gaps = [s[i, a]['p50_us'] - 2 * s[i, L][P99] for i in ROUNDS]
            cuts = [s[i, a][P99] - 2 * s[i, L][P99] for i in ROUNDS]
            assert median(s[i, a]['p50_us'] / s[i, L][P99] for i in ROUNDS) > 2
            print(a, 'p50 above limit', sum(x > 0 for x in gaps), '/8; median excess us p50,p99',
                  median(gaps), median(cuts))
        excess = median(h[MIXED][i, C][CPU] - 1.03 * h[MIXED][i, A][CPU] for i in ROUNDS)
        print('mixed excess CPU us/reply', round(excess, 3))
        for n in (166, 250):
            print(n, depth(h[f'closed-{n}-64']))


if __name__ == '__main__':
    x64, arm64 = map(Path, sys.argv[1:])
    # Separate counters jobs, both on x64. Use the increase in looks/reply, not CPU timings.
    screens = [replay(x64, 'x86_64', .1887 - .0199), replay(arm64, 'aarch64', .1878 - .0200)]
    for screen in screens:
        alternatives(*screen)
    for n in (2, 8, 12, 32):
        print(n, 'workers: one busy, residual p99 us', residual(1 / n), 'one half-time block, exposed',
              .5 / n, 'all awake: turn reads/s slow,fast', n * 100, n * 1000, 'extra waiters at most', n - 2,
              'serialized us/batch at saturation', round(11 * 4.29 / n, 2))
