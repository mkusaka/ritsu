#!/usr/bin/env python3
"""Follow-up HTTP/2 pilot: pinned arms, exact cost windows and paired host intervals."""
import argparse
from collections import defaultdict
import json
from math import comb, isfinite
from pathlib import Path
from statistics import median
from types import SimpleNamespace

import costgate
import h2_upload2 as pilot

ARMS = {
    'base': 'de355be03be4d59f700b06bbe4b97b40285656922e5c9a376b05688575c0c5f6',
    'batch': 'd64f8e84cd408ab10c8d448312d16fc1718fcd484a813ec3cc49b47ef7eecfb0',
    'cadence': '4d089791b7e5f92ae0789ea5fafc8169406f58479656eda6d0ea6499c0817223',
    'rows16': '62926331c1be47d307ee096dd0f3bcd43c9943ba912230748e9a18f51beb8a18',
}
ADJACENT = [('batch', 'base'), ('cadence', 'batch'), ('rows16', 'batch')]
PAIRS = [('duplicate', 'batch'), *ADJACENT, *((a, ref) for a in ('batch', 'cadence', 'rows16')
                                             for ref in ('compat', 'tokio'))]
WINDOWS = ('h2-stream', 'h2-duplex', 'h2-mixed')
UNITS = ('instructions', 'rmw', 'allocations', 'bytes')
BOUND = 1.03


def attach_cost_fixture(tree, arm):
    h2 = tree / 'crates/ritsu-http/src/h2'
    driver = h2 / 'driver.rs'
    fixture = (pilot.ROOT / 'perf/h2_upload_cost.rs').read_text()
    token = ' /* batch flag */'
    # Keep the same scripted turns; only the batch arm supplies the new argument.
    (h2 / 'cost_windows.rs').write_text(pilot.swap(fixture, token, '' if arm == 'base' else ', true'))
    with driver.open('a') as f:
        f.write('\n#[cfg(feature = "scripted-peer")]\n#[path = "cost_windows.rs"]\npub(crate) mod cost_windows;\n')
    with (h2.parent / 'lib.rs').open('a') as f:
        f.write('\n#[cfg(feature = "scripted-peer")]\npub use h2::driver::cost_windows::cost_window;\n')
    gate = tree / 'perf/connmem/src/cost_gate.rs'
    gate.write_text(pilot.swap(gate.read_text(), '        "h2-stream" => {', '''        "h2-duplex" | "h2-mixed" => {
            ritsu_http::cost_window(name == "h2-mixed", n, |window| measure(window));
        }
        "h2-stream" => {'''))


def interval(values):
    """Central exact two-sided 95% sign interval, without a normal approximation."""
    n = len(values)
    if not 10 <= n <= 20:
        return None
    ordered = sorted(values)
    rank = max(k for k in range(1, n // 2 + 1)
               if 40 * sum(comb(n, i) for i in range(k)) <= 2**n)
    return ordered[rank - 1], median(ordered), ordered[-rank]


def verdict(band):
    if band is not None:
        if band[2] < BOUND:
            return 'pass'
        if band[0] > BOUND:
            return 'miss'
    return 'inconclusive'


def ratios(rounds, arm, control, metric):
    pairs = []
    for row in rounds:
        a, b = (row['rows'][label] for label in (arm, control))
        if ('error' not in a and 'error' not in b
                and all(isfinite(x.get(metric, 0)) and x.get(metric, 0) > 0 for x in (a, b))):
            pairs.append(a[metric] / b[metric])
    return pairs


def timed_summary(paths):
    hosts = defaultdict(dict)
    boots, harnesses, architectures = set(), set(), defaultdict(int)
    expected = {(cell, tls) for cell, *_ in pilot.QUICK if cell != 'burst100' for tls in (False, True)}
    for path in paths:
        if not (path / 'pairs.jsonl').is_file():
            print(f'No timing receipt: {path.name}')
            continue
        boot, arch, harness = (path / 'identity.txt').read_text().split()
        if boot in boots or arch not in ('x86_64', 'aarch64'):
            raise ValueError(f'duplicate or unknown host: {path}')
        boots.add(boot)
        harnesses.add(harness)
        architectures[arch] += 1
        rounds = defaultdict(list)
        for line in (path / 'pairs.jsonl').read_text().splitlines():
            row = json.loads(line)
            rounds[row['cell'], row['tls']].append(row)
        if set(rounds) != expected or any(sorted(r['round'] for r in rows) != list(range(6))
                                           for rows in rounds.values()):
            print(f'Incomplete timing receipt: {path.name}')
            continue
        for cell, rows in rounds.items():
            hosts[cell][boot] = (arch, rows)
    if not hosts or len(harnesses) != 1 or max(architectures.values()) > 10:
        raise ValueError('mixed harness revisions or more than ten hosts per architecture')
    print('cell | TLS | metric | arm/control | valid x86/ARM | low / median / high | verdict')
    print('--- | --- | --- | --- | --- | --- | ---')
    for (cell, tls), samples in sorted(hosts.items()):
        metrics = ('rss_conn', 'rss_stream') if cell == 'memory' else ('p99_ns', 'cpu_ns')
        for metric in metrics:
            duplicate_power = False
            for arm, control in PAIRS if cell == 'upload' else PAIRS[:4]:
                values = []
                valid = defaultdict(int)
                misses = calibrated = 0
                for arch, rounds in samples.values():
                    pairs = ratios(rounds, arm, control, metric)
                    if len(pairs) >= 5:
                        valid[arch] += 1
                        values.append(median(pairs))
                        dup = ratios(rounds, 'duplicate', 'batch', metric)
                        if len(dup) >= 5 and min(dup) >= 1 / BOUND and max(dup) <= BOUND:
                            calibrated += 1
                            misses += median(pairs) > BOUND
                band = interval(values)
                status = 'descriptive'
                if metric == 'p99_ns':
                    if arm == 'duplicate':
                        duplicate_power = verdict(band) == 'pass'
                    status = verdict(band) if duplicate_power or arm == 'duplicate' else 'duplicate inconclusive'
                elif arm != 'duplicate' and cell != 'upload':
                    status = f'{misses}/{calibrated} calibrated host misses'
                stats = ' / '.join(f'{x:.4f}' for x in band) if band else (
                    f'— / {median(values):.4f} / —' if values else '—')
                print(f'{cell} | {int(tls)} | {metric} | {arm}/{control} | {valid["x86_64"]}/{valid["aarch64"]}'
                      f' | {stats} | {status}')


def count_summary(folder):
    receipts = {arm: costgate.load(folder / f'{arm}-cost.json') for arm in ARMS}
    table = costgate.current_table()
    for arm, receipt in receipts.items():
        if (receipt['revision'] != ARMS[arm] or not receipt['github'] or receipt['compiler'] != costgate.RUST
                or any(receipt[field] != receipts['base'][field]
                       for field in ('architecture', 'atomic_mode', 'boot', 'callgrind', 'libc', 'window'))):
            raise ValueError(f'count receipt mismatch: {arm}')
    arch = receipts['base']['architecture']
    for arm, control in (*ADJACENT, ('cadence', 'base'), ('rows16', 'base')):
        left, right = (receipts[a]['rounds'] for a in (control, arm))
        for op, cores in [('h2-stream', costgate.CORES), *((w, ('ritsu',)) for w in WINDOWS[1:])]:
            for core in cores:
                name = f'{op}/{core}'
                for unit in UNITS:
                    old, new = ([row[name][0][unit] for row in rounds] for rounds in (left, right))
                    key = (arch, costgate.RUST, op, core, unit)
                    tolerance = int(table[key]['tolerance']) if op == 'h2-stream' else 0
                    change = max(new) - min(old)
                    result = ('inconclusive' if len(set(old)) != 1 or len(set(new)) != 1
                              else 'miss' if change > tolerance else 'pass')
                    print(f'{arm}/{control} {name} {unit}: {change:+d} (tolerance {tolerance}) {result}')


def exact(output):
    import tempfile

    revisions = {'base': 'feb5c88bca2ffbc36fabaf634682254615154de7c20f6d92ed607a7f5dfff7fb',
                 'repair': pilot.git('rev-parse', 'HEAD').decode().strip()}
    output.mkdir(parents=True, exist_ok=True)
    opts = SimpleNamespace(operation=WINDOWS, repeats=3, validate=0, controls=False)
    receipts = {}
    for arm, revision in revisions.items():
        with tempfile.TemporaryDirectory() as tmp:
            tree = Path(tmp) / 'tree'
            pilot.prepare(tree, arm, 'plain', revisions=revisions)
            attach_cost_fixture(tree, arm)
            receipts[arm] = costgate.sample(opts, root=tree, revision=revision,
                                            operation_cores={w: ('ritsu',) for w in WINDOWS[1:]})
            costgate.dump(output / f'{arm}-cost.json', receipts[arm])
    base, repair = (receipts[a] for a in ('base', 'repair'))
    for field in ('architecture', 'boot', 'compiler', 'window', 'atomic_mode'):
        if base[field] != repair[field]:
            raise ValueError(f'incomparable {field}')
    table = costgate.current_table()
    ok = True
    for name in base['rounds'][0]:
        op, core = name.split('/')
        for unit in costgate.UNITS:
            old, new = ([r[name][0][unit] for r in receipt['rounds']] for receipt in (base, repair))
            value = min(old)
            if unit == 'instructions' and op == 'h2-stream':
                row = table[(base['architecture'], base['compiler'], op, core, unit)]
                if row['level'] == 'allow':
                    print(f'{name} {unit}: {old} -> {new} report-only')
                    continue
                value = int(row['value'])
            cap = value * 102 // 100 if unit == 'instructions' else value
            status = ('miss' if min(new) > cap else 'inconclusive' if max(new) > cap
                      else 'warn' if max(new) > value else 'pass')
            ok &= status in ('warn', 'pass')
            print(f'{name} {unit}: {old} -> {new}, cap {cap}: {status}')
    return int(not ok)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    sub = p.add_subparsers(dest='command', required=True)
    prepare = sub.add_parser('prepare')
    prepare.add_argument('tree', type=Path)
    prepare.add_argument('arm', choices=ARMS)
    prepare.add_argument('--cost-fixture', action='store_true')
    run = sub.add_parser('run')
    run.add_argument('bins', type=Path)
    run.add_argument('output', type=Path)
    run.add_argument('--smoke', action='store_true', help='one non-qualifying clear duplex round on Linux')
    count = sub.add_parser('count')
    count.add_argument('tree', type=Path)
    count.add_argument('arm', choices=ARMS)
    count.add_argument('receipt', type=Path)
    sub.add_parser('self-test')
    exact_run = sub.add_parser('exact')
    exact_run.add_argument('output', type=Path)
    summary = sub.add_parser('summary')
    summary.add_argument('hosts', type=Path, nargs='+')
    cost_summary = sub.add_parser('count-summary')
    cost_summary.add_argument('folder', type=Path)
    args = p.parse_args()
    if args.command == 'prepare':
        pilot.prepare(args.tree, args.arm, 'plain', revisions=ARMS)
        if args.cost_fixture:
            attach_cost_fixture(args.tree, args.arm)
    elif args.command == 'run':
        return pilot.run(args.bins, args.output, 'plain', ARMS, not args.smoke, revisions=ARMS,
                         control='batch', smoke=args.smoke)
    elif args.command == 'count':
        opts = SimpleNamespace(operation=WINDOWS, repeats=3, validate=0, controls=False)
        receipt = costgate.sample(opts, root=args.tree.resolve(), revision=ARMS[args.arm],
                                  operation_cores={w: ('ritsu',) for w in WINDOWS[1:]})
        costgate.dump(args.receipt, receipt)
    elif args.command == 'exact':
        return exact(args.output)
    elif args.command == 'summary':
        timed_summary(args.hosts)
    elif args.command == 'count-summary':
        count_summary(args.folder)
    else:
        assert interval(range(10)) == (1, 4.5, 8)
        assert interval(range(20)) == (5, 9.5, 14)
        assert verdict(interval([1.02] * 10)) == 'pass'
        assert verdict(interval([1.03] * 10)) == 'inconclusive'
        assert verdict(interval([1.04] * 10)) == 'miss'
        assert verdict(interval([1] * 9)) == 'inconclusive'
        a, b = {'p99_ns': 2}, {'p99_ns': 1}
        assert ratios([{'rows': {'a': a, 'b': b}}, {'rows': {'a': a, 'b': b | {'error': 'lag'}}}],
                      'a', 'b', 'p99_ns') == [2]
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
