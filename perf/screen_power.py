#!/usr/bin/env python3
"""How often a request-cost screen passes without a change and finds a planted loss, from recorded rounds."""
import argparse
from collections import Counter
import csv
import itertools
import math
from pathlib import Path
import random
import statistics

import http1_screen as screen

METRICS = tuple(screen.METRICS)
RIVALS = ('hyper', 'tungstenite')


def read(run):
    """Log values by (arch, host), case and round. A round with a missing or invalid sample is left out."""
    found = {}
    for path in run.glob('*/samples.csv'):
        for row in csv.reader(path.read_text().splitlines()[1:]):
            arch, host, case, rnd, arm = row[:5]
            rate, cpu, p99, peer, launch = map(float, row[6:11])
            if arm not in RIVALS:
                rounds = found.setdefault(arch, {}).setdefault(host, {}).setdefault(case, {})
                values = {'peer_cpu_fraction': peer, 'launch_p99_ns': launch, 'requests_s': rate}
                bad = screen.over_limit(case, arm, values)
                rounds.setdefault(rnd, {})[arm] = None if bad else [math.log(x) for x in (rate, cpu, p99)]
    for case in (case for hosts in found.values() for cases in hosts.values() for case in cases.values()):
        arms = max(map(len, case.values()))
        for rnd in [r for r, x in case.items() if len(x) < arms or None in x.values()]:
            del case[rnd]
    return found


def noise(hosts):
    """Each arm without its own level on that host: only the spread between rounds."""
    result = []
    for cases in hosts.values():
        result.append({})
        for case, rounds in cases.items():
            if len(rounds) > 1:
                scale = math.sqrt(len(rounds) / (len(rounds) - 1))
                level = {arm: [statistics.median(x[arm][m] for x in rounds.values()) for m in range(3)]
                         for arm in next(iter(rounds.values()))}
                result[-1][case] = [[[(v - l) * scale for v, l in zip(x[arm], level[arm])] for arm in level]
                                    for x in rounds.values()]
    return result


def offsets(hosts):
    """What another build of the same commit costs on a host, by case. It holds noise of the rounds too."""
    return [{case: [statistics.median(x['main'][m] - x['present'][m] for x in rounds.values()) for m in range(3)]
             for case, rounds in cases.items() if rounds} for cases in hosts.values()]


def draw(rng, cases, spread, builds):
    """One screen without a change: four builds, each with its own offset on each host."""
    rows = {}
    for arch, host in itertools.product(screen.ARCHES, range(1, max(screen.HOSTS.values()) + 1)):
        source = rng.choice(spread[arch])
        build = [(rng.choice(builds[arch]), rng.choice((-1, 1)) / math.sqrt(2)) for _ in screen.ARMS]
        for case in cases:
            if host > screen.hosts(case) or case not in source:
                continue
            # A screen without this arm lends its build offsets from a like cell of the other one.
            offset = [(b[case if case in b else rng.choice([c for c in b if ('paced' in c) == ('paced' in case)])], s)
                      for b, s in build]
            for rnd in range(screen.ROUNDS):
                arms = rng.sample(rng.choice(source[case]), k=len(source[case][0]))
                arms += rng.choice(source[case])[:len(screen.ARMS) - len(arms)]
                for arm, own, (level, sign) in zip(screen.ARMS, arms, offset):
                    rate, cpu, p99 = (math.exp(x + sign * y) for x, y in zip(own, level))
                    rows[arch, str(host), case, str(rnd), arm] = {
                        'requests_s': 2000 * rate, 'cpu_ns_request': cpu, 'p99_ns': p99,
                        'peer_cpu_fraction': .1, 'launch_p99_ns': 1}
    return rows


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('run', type=Path, help='the artifacts of a recorded screen, one directory for each host')
    cli.add_argument('--builds', type=Path, help='another run, whose main arm is a second build of its present arm')
    cli.add_argument('--screens', type=int, default=1000)
    args = cli.parse_args()
    recorded = read(args.run)
    spread = {arch: noise(hosts) for arch, hosts in recorded.items()}
    builds = {arch: offsets(hosts) for arch, hosts in read(args.builds or args.run).items()}
    names = sorted({case for hosts in recorded.values() for cases in hosts.values() for case in cases})
    # The judge takes the load from the end of the name.
    cases = [f'{name}-paced' if name.startswith('paced') else name for name in names]
    rename = dict(zip(names, cases))
    spread = {arch: [{rename[c]: x for c, x in host.items()} for host in hosts] for arch, hosts in spread.items()}
    rng = random.Random(1)
    verdicts, failed, hits = Counter(), Counter(), Counter()
    for _ in range(args.screens):
        found = screen.effects(draw(rng, cases, spread, builds))
        results = []
        for case, metric in itertools.product(cases, METRICS):
            values = {arch: [x for key, (x, _) in found.items() if (key[0], *key[2:]) == (arch, case, metric)]
                      for arch in screen.ARCHES}
            results.append(screen.decide(case, metric, values))
            if results[-1] != 'pass':
                failed[case, metric] += 1
            if metric == 'requests_s' and case.endswith('-paced'):
                continue
            for arch, loss in itertools.product(screen.ARCHES, (1.05, 1.06, 1.07, 1.08, 1.10)):
                shift = -math.log(loss) if metric == 'requests_s' else math.log(loss)
                worse = values | {arch: [x + shift for x in values[arch]]}
                hits[loss, metric, arch, case] += screen.decide(case, metric, worse) == 'miss'
        verdicts['miss' if 'miss' in results else 'undecided' if 'undecided' in results else 'pass'] += 1
    print(f'{args.screens} screens without a change:', dict(verdicts), 'by cell:', failed.most_common(4))
    for metric in METRICS:
        for loss in sorted({key[0] for key in hits}):
            worst = min((n, key[2:]) for key, n in hits.items() if key[:2] == (loss, metric))
            print(f'{metric}: a loss of {loss - 1:.0%} is found in {worst[0] / args.screens:.1%} or more, least in',
                  *worst[1])


if __name__ == '__main__':
    main()
