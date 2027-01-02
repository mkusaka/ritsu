"""Judge the outstanding controls-only protocol cells, never a replacement."""
import argparse
from collections import Counter, defaultdict
from pathlib import Path
import re
import sys
from statistics import median

from protocells import (CONTROL_ARMS, PACER_LEAD_US, PLACEMENT, SPLIT_LOADS, calibration_cells,
                        on_target, repair_window, request_count, split_placement)
from replacement_atomic import ARM_RUST, NAME as ATOMIC_RECEIPT, X64_RUST, require as require_atomics
from replacement_judge import (FEWER, MISS, OPEN, PASS, SLOWER, checked_protocol, csv_rows,
                               json_file, num, protocol_metrics, quiet, screened)


def screen(hosts, cell, count, load=None, *, historical=False):
    # The fresh process of the same present binary plays the role under test.
    arms = ('present', 'tokio', 'present-again')
    metrics = protocol_metrics(cell)
    if load in SPLIT_LOADS:
        # A fixed offer cannot establish a throughput ceiling.
        judged = SLOWER if load == 'moderate' else FEWER
        metrics = {m: rule for m, rule in metrics.items() if rule == judged}
    common = {h: {r: block for r, block in rounds.items() if all(
        a in block and checked_protocol(block[a]) and on_target(load, cell, block[a]) and not block[a].get('duplicate')
        and all(num(block[a].get(m)) for m in metrics) for a in CONTROL_ARMS)} for h, rounds in hosts.items()}
    steady = {h: rounds for h, rounds in common.items() if len(rounds) >= 8 and all(
        quiet([block[a][m] for block in rounds.values()]) for m in metrics for a in arms[:2])}
    if historical:
        steady = common
    if len(steady) != len(hosts):
        return OPEN, {}, [len(r) for r in common.values()], {}
    equal, ratios, _ = screened(steady, arms, metrics, checked_protocol, count=count)
    if not historical and equal == PASS and any(not .9 <= ratio[0] <= 1.1 for ratio in ratios.values()):
        equal = MISS
    plants = {}
    for metric, (direction, _, _) in metrics.items():
        planted = {h: {r: {**block, 'present-again': {**block['present-again'],
            metric: float(block['present-again'][metric]) * (1.15 if direction == '<' else .85)}}
            for r, block in rounds.items()} for h, rounds in steady.items()}
        plants[metric], _, _ = screened(planted, arms, {metric: metrics[metric]}, checked_protocol, count=count)
    return equal, plants, [len(r) for r in common.values()], ratios


def fit(info, arch, load):
    if load in SPLIT_LOADS:
        groups = info.get('core_groups', [])
        cpus = [cpu for group in groups for cpu in group]
        return (bool(cpus) and len(set(cpus)) == len(cpus) and all(cpu.isdecimal() for cpu in cpus)
                and split_placement(groups, arch, load) == (info['server_cpus'], info['client_cpus'][load], info['workers']))
    width, closed_clients = PLACEMENT[arch]
    server = (info.get('server_cpus') or '').split(',')
    clients = info['client_cpus'][load]
    return (info['workers'] == width and len(set(server)) == width and all(s.isdecimal() for s in server)
            and len(set(clients)) == (closed_clients if load == 'closed' else 2)
            and len(clients) == len(set(clients)) and all(c.isdecimal() for c in clients)
            and set(server).isdisjoint(clients))


def report(roots, revision, arch, load, *, repair=False):
    wanted = calibration_cells(arch, load, repair)
    trial = load in SPLIT_LOADS
    cells = defaultdict(lambda: defaultdict(dict))
    narrow = set()
    hosts = set()
    expected = {str(n) for n in range(1, 4 if load == 'closed' else 5)}
    toolchain = ARM_RUST if arch == 'aarch64' else X64_RUST
    for path in sorted({f for root in roots for f in root.rglob('protocol-cells.csv')}):
        info = json_file(path.with_name('protocol-build.json'))
        if info.get('arch') != arch or load not in info.get('client_cpus', {}):
            continue
        host = info['host']
        if not (info.get('calibration') and not info.get('smoke') and info.get('candidate') is None
                and info['present'] == revision and info['toolchain'] == toolchain and info['rounds'] == 10
                and info['seconds'] == (repair_window(load) if repair else 2)
                and info['lanes'] == (4 if load == 'moderate' else 16)
                and info['pacer_lead_us'] == (0 if load == 'capacity' else PACER_LEAD_US)
                and host in expected and host not in hosts):
            raise ValueError(f'different revision, calibration profile or duplicate host: {path}')
        hosts.add(host)
        if arch == 'aarch64':
            data = json_file(path.with_name(ATOMIC_RECEIPT))
            require_atomics(data, revision, ARM_RUST, CONTROL_ARMS)
            if data['arms']['present']['sha256'] != data['arms']['present-again']['sha256']:
                raise ValueError(f'present repeat used another executable: {path}')
        if trial:
            hashes = info.get('sha256', {})
            if (set(hashes) != set(CONTROL_ARMS) or hashes['present'] != hashes['present-again']
                    or hashes['present'] == hashes['tokio']
                    or not all(re.fullmatch('[0-9a-f]{64}', h) for h in hashes.values())
                    or (arch == 'aarch64' and any(data['arms'][a]['sha256'] != hashes[a] for a in CONTROL_ARMS))):
                raise ValueError(f'wrong calibration executable: {path}')
        if load == 'moderate':
            stall = json_file(path.with_name('client-stall.json'))
            if (stall.get('valid') != 0 or stall.get('requests') != 4000 or stall.get('errors') != 0
                    or not num(stall.get('lag99_ns')) or stall['lag99_ns'] < 100_000_000):
                raise ValueError(f'missing or undetected client stall: {path}')
        runner = json_file(path.parent.parent / 'runner.json')
        if (runner.get('environment') != 'github-hosted' or runner.get('arch') != arch
                or not num(runner.get('seconds')) or not fit(info, arch, load)):
            narrow.add(host)
        for row in csv_rows(path):
            key = row['protocol'], row['cell'], row['load']
            if key not in wanted:
                if trial:
                    raise ValueError(f'unexpected split calibration cell: {key}')
                continue
            if row['arm'] not in CONTROL_ARMS or row['host'] != host or not 1 <= int(row['round']) <= 10:
                raise ValueError(f'wrong arm, host or round: {path}')
            if not row['failure']:
                requests = request_count(*key, info['seconds'])
                connections = requests if key[1] == 'fresh' else 0
                if (num(row['offered']), num(row['requests']), num(row['accepted']), num(row['replied_connections'])) != (
                        requests, requests, connections, connections):
                    raise ValueError(f'wrong request or connection count: {path}')
            block = cells[key][host].setdefault(row['round'], {})
            if row['arm'] in block:
                raise ValueError(f'duplicate calibration receipt: {path}')
            block[row['arm']] = row
    totals = Counter()
    for key in wanted:
        samples = cells[key]
        equal, plants, rounds, ratios = screen(samples, key[1], len(expected), load)
        if trial:
            distances = defaultdict(list)
            for host, blocks in sorted(samples.items()):
                vote, losses, common, pair = screen({host: blocks}, key[1], 1, load)
                # Both ratios have the same repeat numerator and the same common rounds.
                comparison = {m: (repeat, tokio / repeat) for m, (repeat, tokio) in pair.items()}
                for metric, (_, distance) in comparison.items():
                    distances[metric].append(distance)
                print('/'.join(key), host, 'common', common, 'repeat/present, present/Tokio', comparison, 'plants', losses)
                if vote != PASS:
                    equal = vote
                for metric, status in losses.items():
                    if status != MISS:
                        plants[metric] = status
            print('present/Tokio', {m: median(values) for m, values in distances.items()})
        failed = any(r['failure'] or r['errors'] != '0' for rounds_ in samples.values()
                     for block in rounds_.values() for r in block.values())
        missed = [m for m, status in plants.items() if status != MISS]
        unfit = sorted(narrow | (expected - samples.keys()))
        status = 'unfit placement or missing host' if unfit else 'unfit replies' if failed else equal if equal != PASS else 'plant escaped' if missed else PASS
        totals[status] += 1
        print('/'.join(key), status, 'unfit hosts', unfit, 'common', rounds, 'unseen', ','.join(missed) or '-',
              'ratios', {m: round(v[0], 3) for m, v in ratios.items()})
    print(dict(totals))
    return 0 if totals == {PASS: len(wanted)} else 2


def historical():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--revision', required=True)
    p.add_argument('--arch', choices=('x86_64', 'aarch64'), required=True)
    p.add_argument('--workers', type=int, choices=(1, 2), required=True)
    p.add_argument('--lanes', type=int, choices=(8, 16), default=16)
    p.add_argument('--hosts', type=int, default=3)
    p.add_argument('roots', type=Path, nargs='+')
    args = p.parse_args()
    if args.hosts < 3:
        p.error('need at least three distinct hosts')
    cells = defaultdict(lambda: defaultdict(lambda: defaultdict(dict)))
    for path in sorted({f for root in args.roots for f in root.rglob('protocol-cells.csv')}):
        info = json_file(path.with_name('protocol-build.json'))
        if not (info.get('calibration') and info.get('headroom') and not info.get('smoke') and
                info['present'] == info['candidate'] == args.revision and info['arch'] == args.arch and
                info['toolchain'] == '1.101.0' and info['rounds'] == 10 and info['seconds'] == 2 and
                info['workers'] == args.workers and info['lanes'] == args.lanes):
            raise ValueError(f'different revision or calibration profile: {path}')
        for row in csv_rows(path):
            key = row['protocol'], row['cell'], row['load']
            if row['arm'] not in CONTROL_ARMS or row['host'] != str(info['host']):
                raise ValueError(f'wrong arm or host: {path}')
            block = cells[key][row['host']][row['round']]
            if row['arm'] in block:
                raise ValueError(f'duplicate calibration receipt: {path}')
            block[row['arm']] = row
    totals = Counter()
    for key in product(SHIPPED, CELLS, ('closed', 'paced')):
        if key not in cells:
            totals['missing'] += 1
            print('/'.join(key), 'missing')
            continue
        hosts = cells[key]
        equal, plants, rounds, ratios = screen(hosts, key[1], args.hosts, historical=True)
        failures = Counter(reason for host in hosts.values() for block in host.values() for row in block.values()
                           for reason in ('cpu', 'late', 'reply') if
                           {'cpu': (num(row['client_cpu']) or 0) > .9, 'late': (num(row['lag99_ns']) or 0) > 100000,
                            'reply': bool(row['failure'] or row['errors'] != '0')}[reason])
        missed = [m for m, status in plants.items() if status != MISS]
        status = equal if equal != PASS else 'plant escaped' if missed else PASS
        totals[status] += 1
        print('/'.join(key), status, 'common', rounds, 'invalid', dict(failures), 'unseen', ','.join(missed) or '-',
              'ratios', {m: round(v[0], 3) for m, v in ratios.items()})
    print(dict(totals))
    return 0 if totals == {PASS: len(SHIPPED) * len(CELLS) * 2} else 2


def main():
    if '--workers' in sys.argv[1:]:
        return historical()
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--revision', required=True)
    p.add_argument('--arch', choices=PLACEMENT, required=True)
    p.add_argument('--calibration-load', choices=('closed', 'paced', *SPLIT_LOADS), required=True)
    p.add_argument('--repair', action='store_true', help='require the longer repair profile')
    p.add_argument('roots', type=Path, nargs='+')
    args = p.parse_args()
    return report(args.roots, args.revision, args.arch, args.calibration_load, repair=args.repair)


if __name__ == '__main__':
    raise SystemExit(main())
