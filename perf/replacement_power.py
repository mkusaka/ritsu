"""What the rule of the free runners can see: resample recorded rounds through the judge.

A random recorded host stands for each host of a screen and its rounds are drawn again. Every arm loses
its own level on that host, so no result of the candidate is used and all arms are equal. Another
build of the same source differs too, by an offset for each arm and host. Read this for an architecture
before its verdict, on the rounds of its own run."""
import argparse
from contextlib import redirect_stdout
import io
from math import exp, log, sqrt
from pathlib import Path
import random
from statistics import median, quantiles

from baseline import DEPTH_CONTROLS, DEPTH_ONE, REPEAT, SCREEN_ROUNDS, STAGE1_HOSTS, STAGE2_HOSTS
from replacement_judge import DEPTH_METRICS, OPEN, SLOWER, Evidence, depth_ok, judge, num, screened, small_load_ok
from replacement_repeats import rescreen


def build_spread(metric, scene):
    """From the two builds of one commit in the HTTP/1 and HTTP/2 screens, both architectures."""
    return .025 if metric.startswith('p9') and 'closed' not in str(scene) else .011


def resample(scene, hosts, metrics, *, count, both, screens=1000, loss=0, seed=1):
    """Share of screens that pass, and the smallest loss of each metric that is found in 90% of them.

    `hosts` holds one list of rounds for each host, and a round is {arm: {metric: value}} in the order
    present, Tokio, trial (which can be a second present run). `loss` makes the trial worse in every metric."""
    rng = random.Random(seed)
    arms = tuple(hosts[0][0])
    pools = []
    for rounds in hosts:
        scale = sqrt(len(rounds) / (len(rounds) - 1))
        level = {(a, m): median(log(r[a][m]) for r in rounds) for a in arms for m in metrics}
        pools.append([{a: {m: scale * (log(r[a][m]) - level[a, m]) for m in metrics} for a in arms} for r in rounds])
    worse = {m: log(1 + loss) * (1 if limit[0] == '<' else -1) for m, limit in metrics.items()}
    passed, seen = 0, {m: [] for m in metrics}
    for _ in range(screens):
        screen = {}
        for host in range(count):
            pool = rng.choice(pools)
            shift = {(a, m): rng.gauss(0, build_spread(m, scene)) + worse[m] * (a == arms[2]) for a in arms for m in metrics}
            screen[host] = {n: {a: {m: exp(v + shift[a, m]) for m, v in cells.items()} for a, cells in row.items()}
                            for n, row in enumerate(rng.choices(pool, k=SCREEN_ROUNDS))}
        status, ratios, _ = screened(screen, arms, metrics, lambda _: True, count=count, both=both)
        passed += status == 'pass'
        for m, (direction, limit, _) in metrics.items():
            effects = [log(r) - log(limit) if direction == '<' else log(limit) - log(r) for r in ratios[m][:2 if both else 1]]
            seen[m].append(max(effects))
    # A loss moves every effect by the same amount.
    return passed / screens, {m: exp(-quantiles(e, n=10)[0]) - 1 for m, e in seen.items()}


class Recorded(Evidence):
    def screen(self, key, metrics, valid, *, count=STAGE2_HOSTS, arms=None, both=False, again=None, repeat=None):
        arms = arms or self.arms
        hosts = [[{a: {m: num(row[a][m]) for m in metrics} for a in arms} for row in rounds.values()
                  if all(a in row and valid(row[a]) and all(num(row[a].get(m)) for m in metrics) for a in arms)]
                 for rounds in self.samples.get(key, {}).values()]
        hosts = [h for h in hosts if len(h) >= 5]
        if hosts:
            share, seen = resample(key, hosts, metrics, count=count, both=both)
            self.lines.append(f'{key}: {len(hosts)} recorded hosts, {count} in a screen; equal arms pass {share:.1%}; '
                              'found in 90%: ' + ', '.join(f'{m} {v:.1%}' for m, v in seen.items()))
        return 'no verdict'

    def single_p99(self, key):
        pools = []
        for host, rounds in self.samples.get(key, {}).items():
            if key in self.single_models and self.single_models[key].get(host) is None:
                continue
            pair = ('ritsu', REPEAT)
            rows = [{a: num(r[a]['p99_us']) for a in pair} for r in rounds.values() if all(
                a in r and not r[a].get('duplicate') and small_load_ok(r[a], burst=False) and num(r[a].get('p99_us')) for a in pair)]
            if 5 * len(rows) >= 4 * SCREEN_ROUNDS:
                present = [r[a] for r in rows for a in pair]
                pools.append((present, present))
        if len(pools) >= 3:
            stats = rescreen(pools, SLOWER[1])
            self.lines.append(f'{key}: {len(pools)} present-repeat hosts; 2000 control-only screens: {dict(sorted(stats.items()))}')
        return OPEN


class DepthControls(Evidence):
    depth_arms = DEPTH_CONTROLS

    def report(self):
        qualified = True
        metrics = DEPTH_METRICS
        for scene in DEPTH_ONE:
            hosts = []
            for host, rounds in sorted(self.samples.get(('depth', 'aarch64', 1, scene), {}).items()):
                valid = [{a: {m: num(row[a][m]) for m in metrics} for a in self.depth_arms
                          if a in row and not row[a].get('duplicate') and depth_ok(row[a])
                          and all(num(row[a].get(m)) for m in metrics)} for row in rounds.values()]
                matches = [row for row in valid if len(row) == len(self.depth_arms)]
                counts = ', '.join(f'{a} {sum(a in row for row in valid)}/{SCREEN_ROUNDS}' for a in self.depth_arms)
                print(f'{scene} host {host}: {counts}; common {len(matches)}/{SCREEN_ROUNDS}')
                if 5 * len(matches) >= 4 * SCREEN_ROUNDS:
                    hosts.append(matches)
                else:
                    qualified = False
            if len(hosts) != 3:
                qualified = False
                continue
            share, seen = resample(scene, hosts, metrics, count=STAGE1_HOSTS, both=True)
            print(f'{scene}: equal arms pass {share:.1%}; found in 90%: ' + ', '.join(f'{m} {v:.1%}' for m, v in seen.items()))
        return 0 if qualified else 2


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--revision', required=True)
    parser.add_argument('--depth-controls', action='store_true', help='qualify the three ARM64 controls-only depth hosts')
    parser.add_argument('roots', type=Path, nargs='+')
    args = parser.parse_args()
    if args.depth_controls:
        return DepthControls(args.roots, args.revision).report()
    evidence = Recorded(args.roots, args.revision)
    evidence.lines = []
    with redirect_stdout(io.StringIO()):
        judge(evidence)
    print('\n'.join(evidence.lines) or 'no recorded cell')


if __name__ == '__main__':
    raise SystemExit(main())
