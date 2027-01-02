"""Offline repeat audit; never builds or runs a runtime. See task-core-swap-checks.md."""
import argparse
from collections import Counter, defaultdict
import json
from pathlib import Path
import random
import re
from statistics import median

from baseline import CANDIDATE, REPEAT, SCREEN_ROUNDS, SINGLE_CELLS, SINGLE_MAX_HOSTS, SINGLE_VOTES, STAGE1_HOSTS
from replacement_judge import SLOWER, agree, csv_rows, depth_ok, load_ok, num, small_load_ok


def mean_pair(a, b):
    return (a + b) / 2


def rescreen(pools, limit, *, count=STAGE1_HOSTS, screens=2000, seed=1, loss_factor=1.15):
    """Draw four same-binary medians from each host; shifts affect both trial labels."""
    rng = random.Random(seed)
    tallies = Counter()
    for _ in range(screens):
        legacy, ratios, omitted = [], [], []
        for slot in range(SINGLE_MAX_HOSTS):
            control, trial = rng.choice(pools)
            p, pp, c, cc = (median(rng.choices(pool, k=SCREEN_ROUNDS)) for pool in (control, control, trial, trial))
            stable = agree(p, pp, limit) and agree(c, cc, limit)
            if slot < count:
                legacy.append((c / p, stable))
            if stable:
                ratios.append(mean_pair(c, cc) / mean_pair(p, pp))
            else:
                omitted.append(mean_pair(c, cc) / mean_pair(p, pp))
            if slot + 1 >= count and len(ratios) >= SINGLE_VOTES:
                break
        score = median(ratios) if len(ratios) >= SINGLE_VOTES else None
        legacy_score = median(r for r, _ in legacy)
        tallies['old_equal_pass'] += legacy_score <= limit
        tallies['old_all_loss_miss'] += legacy_score * loss_factor > limit
        if any(not stable for _, stable in legacy):
            tallies['old_plant'] += 1
            tallies['old_plant_pass'] += median(r * (1 if stable else loss_factor) for r, stable in legacy) <= limit
        if score is None:
            tallies['open'] += 1
        else:
            tallies['equal_pass'] += score <= limit
            tallies['all_loss_miss'] += score * loss_factor > limit
        if omitted:
            # A loss on only the omitted hosts cannot move the voting median.
            tallies['plant'] += 1
            tallies['plant_pass'] += score is not None and score <= limit
    return tallies


def audience(path):
    env = path.with_name('environment.txt')
    if env.is_file():
        text = env.read_text()
        arch = re.search(r'(?m)^host: (x86_64|aarch64)-unknown-linux-gnu$', text)
        model = re.search(r'(?m)^Model name:\s*(.+)$', text)
        if arch and 'release: 1.101.0' in text.splitlines():
            return arch[1], model[1].strip() if model else 'unknown model'
    return None, 'unknown model'


def baseline_windows(path):
    build = path.with_name('baseline-build.json')
    if not build.is_file():
        return
    meta = json.loads(build.read_text())
    scenes = defaultdict(lambda: defaultdict(dict))
    placement = path.with_name('placement.json')
    isolated = placement.is_file() and json.loads(placement.read_text()).get('physical_disjoint') is True
    for row in csv_rows(path):
        r = scenes[row['scenario']][int(row['round'])].setdefault(row['runtime'], {})
        r[row['metric']] = row['value']
        r['isolated'] = isolated
    for scene, rounds in scenes.items():
        def valid(r):
            if scene.startswith(('burst-5000', 'single-5000')):
                return small_load_ok(r, scene.startswith('burst'))
            if scene.startswith('closed-') and int(meta['rounds']) == SCREEN_ROUNDS:
                return depth_ok(r)
            if scene in ('tail-busy', 'tail-block', 'tail-one', 'tail-spike200'):
                return load_ok(r, spinning=True, tail=True)
            if scene.startswith('quota-'):
                return load_ok(r, spinning=True, quota=scene == 'quota-half-cpu')
            if scene.startswith('help-'):
                return r.get('isolated') and num(r.get('lost')) == 0 and (scene != 'help-half-cpu' or num(r.get('throttled_us')))
            if scene == 'burst-after-rest':
                return r.get('isolated') and num(r.get('replies')) == 800 and num(r.get('burst_send_p99_us')) is not None and num(r.get('burst_send_p99_us')) < 1000 and num(r.get('client_cpu_share')) is not None and num(r.get('client_cpu_share')) <= .9
            return True  # Lifecycle and idle use absolute rules, not p99 endorsement.
        yield int(meta['workers']), scene, [{a: row for a, row in arms.items() if valid(row)} for _, arms in sorted(rounds.items())]


def pilot_windows(path):
    rounds = defaultdict(dict)
    for row in csv_rows(path):
        if row['tool'] == 'timing' and row['cell'] in SINGLE_CELLS and row['arm'] in ('ritsu', 'tokio'):
            rounds[int(row['round'])].setdefault(row['arm'], {})[row['metric']] = row['value']
    if rounds:
        # The saved pilots only time the 64-connection cell; their writers checked load first.
        yield 2, 'single-5000-64', [r for _, r in sorted(rounds.items())]


def protocol_windows(path):
    build = path.with_name('protocol-build.json')
    if not build.is_file():
        return
    meta = json.loads(build.read_text())
    if meta.get('smoke') or int(meta['rounds']) < 5:
        return
    scenes = defaultdict(lambda: defaultdict(dict))
    for row in csv_rows(path):
        if (row['valid'] == '1' and row['errors'] == '0' and not row['failure'] and num(row['requests'])
                and num(row['client_cpu']) is not None and num(row['client_cpu']) <= .9
                and num(row['lag99_ns']) is not None and num(row['lag99_ns']) <= 100000):
            scene = '/'.join(row[k] for k in ('protocol', 'cell', 'load'))
            scenes[scene][int(row['round'])][row['arm']] = row
    for scene, rounds in scenes.items():
        yield int(meta['workers']), 'protocol/' + scene, [r for _, r in sorted(rounds.items())]


def limits(scene):
    if scene.startswith('single-5000'):
        return dict(p99_us=1.10, cpu_us=1.03)
    if scene.startswith('burst-5000'):
        return dict(cpu_us=1.03)
    if scene.startswith('closed-'):
        return dict(p99_us=1.03, cpu_us=1.03, per_second=1/.98)
    if scene.startswith('tail-'):
        return dict(p999_us=1.10)
    if scene.startswith('quota-'):
        return dict(p99_us=1.10) if scene == 'quota-two-cpus' else dict(p99_us=1.10, p999_us=1.10, cpu_us=1.10, per_second=1/.90)
    if scene.startswith('help-'):
        return dict(p99_us=1.10, cpu_us=1.10, per_second=1/.90)
    if scene == 'burst-after-rest':
        return dict(burst_last_p99_us=1.10)
    if scene.startswith('protocol/'):
        metrics = dict(p99_ns=1.10, cpu_ns_per_request=1.10, rps=1/.90, upload_Bps=1/.90, download_Bps=1/.90)
        return metrics | (dict(accepted_per_s=1/.90, replied_connections_per_s=1/.90) if '/fresh/' in scene else {})
    return {}


def audit(paths, pools, duplicates, *, stage):
    sources = {'any.csv': baseline_windows, 'quota.csv': baseline_windows, 'swap.csv': baseline_windows,
               'samples.csv': pilot_windows, 'protocol-cells.csv': protocol_windows}
    for path in sorted({p for root in paths for p in root.rglob('*.csv') if p.name in sources}):
        arch, model = audience(path)
        if not arch:
            continue
        for width, scene, rows in sources[path.name](path):
            if width != 2 and scene in SINGLE_CELLS:
                continue
            for metric, limit in limits(scene).items():
                repeats = [('ritsu', REPEAT), (CANDIDATE, f'{CANDIDATE}@again'), (CANDIDATE, f'{CANDIDATE}@h32')]
                if width == 2:
                    repeats.append((CANDIDATE, f'{CANDIDATE}@w2'))
                real = set()
                key = stage, arch, width, scene, metric
                for arm, again in repeats:
                    values = [(num(r.get(arm, {}).get(metric)), num(r.get(again, {}).get(metric))) for r in rows]
                    pairs = [(a, b) for a, b in values if a and b]
                    if len(pairs) >= max(4, (4 * len(rows) + 4) // 5):
                        real.add(arm)
                        duplicates[key]['repeat'].append((model, arm, *map(median, zip(*pairs))))
                for arm in ('ritsu', 'tokio', 'present'):
                    values = [v for r in rows if (v := num(r.get(arm, {}).get(metric)))]
                    if len(values) < max(4, (4 * len(rows) + 4) // 5):
                        continue
                    if arm not in real:
                        duplicates[key]['split'].append((model, arm, median(values[::2]), median(values[1::2])))
                    pools[key][arm].append(values)


def report(pools, duplicates):
    for key, records in sorted(duplicates.items()):
        stage, arch, width, scene, metric = key
        limit = limits(scene)[metric]
        print(f'{stage} {arch} w{width} {scene} {metric}, repeat cap {limit:.3f}')
        for kind, windows in sorted(records.items()):
            bad = [(m, a, round(p, 3), round(q, 3)) for m, a, p, q in windows if not agree(p, q, limit)]
            print(f'  {kind}: {len(bad)}/{len(windows)} disagree, worst {max(max(p,q)/min(p,q) for _,_,p,q in windows):.3f}', bad)
        if ((scene in SINGLE_CELLS and metric == 'p99_us') or
                any(not agree(p, q, limit) for windows in records.values() for _, _, p, q in windows)):
            rate = metric in ('per_second', 'rps', 'accepted_per_s', 'replied_connections_per_s', 'upload_Bps', 'download_Bps')
            for arm, values in sorted(pools[key].items()):
                if len(values) >= 3:
                    if rate:
                        values = [[1/v for v in host] for host in values]
                    result = rescreen([(v, v) for v in values], limit, loss_factor=1/.85 if rate else 1.15)
                    print(f'  {arm} {len(values)} hosts (10 vs hypothetical 9-of-20): {dict(sorted(result.items()))} per 2000 screens')
                else:
                    print(f'  {arm}: only {len(values)} recorded hosts; no power estimate')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for group in ('attempt1', 'pilots', 'depth', 'stage2', 'xeon'):
        parser.add_argument('--' + group, type=Path, nargs='+', default=[])
    args = parser.parse_args()
    pools, duplicates = defaultdict(lambda: defaultdict(list)), defaultdict(lambda: defaultdict(list))
    for stage in ('attempt1', 'pilots', 'depth', 'stage2', 'xeon'):
        audit(getattr(args, stage), pools, duplicates, stage='xeon-affinity' if stage == 'xeon' else stage)
    xeon = []
    for root in args.xeon:
        for path in sorted(root.rglob('samples.jsonl')):
            arch, model = audience(path)
            if not arch:
                continue
            by_arm = defaultdict(lambda: defaultdict(dict))
            for row in map(json.loads, path.read_text().splitlines()):
                if row.get('label') in ('A', 'B') and num(row.get('p99_us')):
                    by_arm[row['arm']][row['round']][row['label']] = row['p99_us']
            replay = {}
            for arm, rounds in by_arm.items():
                samples = [(r['A'], r['B']) for r in rounds.values() if len(r) == 2]
                if len(samples) >= 8:
                    key = 'xeon', arch, 2, 'single-5000-64', 'p99_us'
                    duplicates[key]['repeat'].append((model, arm, *map(median, zip(*samples))))
                    replay[arm] = [v for pair in samples for v in pair]
                    if arm != CANDIDATE:
                        pools[key][arm].append(replay[arm])
            if set(replay) >= {'ritsu', CANDIDATE}:
                present, twin = replay['ritsu'], replay[CANDIDATE]
                scale = median(present) / median(twin)
                xeon.append((present, [x * scale for x in twin]))
    report(pools, duplicates)
    if len(xeon) >= 3:
        print('Xeon-only sensitivity, equalized present / historical same-binary prototype shape:',
              dict(sorted(rescreen(xeon, SLOWER[1]).items())), 'per 2000 screens')


if __name__ == '__main__':
    main()
