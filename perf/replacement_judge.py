"""Judge exact-revision replacement evidence; missing or unqualified evidence stays open. Needs Python 3.10 or newer."""
import argparse
from collections import Counter, defaultdict
import csv
import itertools
import json
import math
from math import log
from pathlib import Path
import re
from statistics import median, quantiles

from baseline import (
    CANDIDATE, CANDIDATES, CONFIRMATION_ARMS, CONFIRMATION_BASE, CONFIRMATION_FIXED,
    DEPTH_ARMS, DEPTH_ONE, HELP_BLOCKS, MICRO, REPEAT, SCREEN_ROUNDS, SINGLE_CELLS, SINGLE_MAX_HOSTS, SINGLE_VOTES,
    STAGE1_HOSTS, STAGE2_HOSTS, TAIL_BUSY_HOSTS, TAILS, receipt_kinds,
)
from gatecensus import MEMORY_CYCLES, OVERLOAD_CYCLES, HeldGrowth, LiveGrowth, check_live, check_rss
from protocells import ARMS as PROTOCOL_ARMS, CELLS, SHIPPED
from replacement_atomic import ARM_RUST, NAME as ATOMIC_RECEIPT, X64_RUST, require as require_atomics
from replacement_restarts import MIN_HOSTS, MIN_ROUNDS, RESTART_ROUNDS, WINDOW_MS, assess

PASS, MISS, OPEN = 'pass', 'miss', 'no verdict'
ARCHES = ('x86_64', 'aarch64')
CONTROLS = ('ritsu', 'tokio')
ARMS = (*CONTROLS, *CANDIDATES)
SERVICE_ARMS = ('present', 'tokio', 'candidate')
UNSEEN = ('# A smaller loss can pass. Found in 90% of the screens of recorded x64 rounds: small-load CPU 4.0%, depth CPU 3.4%, '
          'p99 3.6% and rate 2.4%, protocol CPU 12% and p99 13 to 19%, tail-busy p99.9 21%.\n'
          '# Unknown on ARM64: read replacement_power.py on its own rounds before a verdict.')
SLOWER, FEWER = ('<', 1.10, 0), ('>', .90, 0)  # Against the present core.
DEPTH_METRICS = {'cpu_us': ('<', 1.03, 0), 'p99_us': ('<', 1.03, 0), 'per_second': ('>', .98, 0)}
HELD_P99_US, PLANT_HELD_US = 3_000, 25_000  # Help under a CPU shortage, and its planted loss.
SHUTDOWN_P99_US = 1_000  # Absolute, because a few tens of microseconds matter to nobody.
OVERLOAD_MEMORY = ('heap_bytes', 'client_heap_bytes', 'rss_bytes', 'client_rss_bytes', 'free_bytes')


def combine(items):
    values = list(items)
    return MISS if MISS in values else PASS if values and all(v == PASS for v in values) else OPEN


def csv_rows(path):
    with path.open(newline='') as f:
        yield from csv.DictReader(f)


def json_file(path):
    return json.loads(path.read_text()) if path.is_file() else {}


def num(value):
    try:
        n = float(value)
        return n if math.isfinite(n) and n >= 0 else None
    except (TypeError, ValueError):
        return None


def has(row, *keys):
    return all(num(row.get(k)) is not None for k in keys)


def quiet(values):
    lo, middle, hi = quantiles(map(float, values), n=4, method='inclusive')
    return hi - lo <= .1 * middle


def paired(hosts, arms, metrics, valid, *, best=False, hard=False, again=None, minimum=5):
    """Keep common rounds, select a reference from controls only, then read our arm."""
    summary = {}
    for host, rounds in sorted(hosts.items()):
        matches = [row for row in rounds.values() if all(
            a in row and not row[a].get('duplicate') and valid(row[a]) and has(row[a], *metrics)
            for a in (*arms, again) if a)]
        if len(matches) < minimum:
            continue
        if not hard and any(not quiet([r[a][m] for r in matches]) for a in arms[:2] for m in metrics):
            continue
        if again and any(
            any(not num(r[arms[2]][m]) for r in matches)
            or abs(median(num(r[again][m]) / num(r[arms[2]][m]) for r in matches) - 1) > .03 for m in metrics
        ):
            continue
        columns = {m: tuple(median(num(r[a][m]) for r in matches) for a in arms) for m in metrics}
        summary[host] = columns, matches
    medians = {m: tuple(median(c[m][a] for c, _ in summary.values()) for a in range(3)) for m in metrics} if summary else {}
    # An architecture needs at least three hosts and no supplied host that silently vanished.
    enough = len(summary) >= 3 and len(summary) == len(hosts)
    failed = False
    for metric, (direction, fraction, floor) in metrics.items():
        if not (enough or hard):
            continue
        for columns, matches in summary.values():
            p, t, c = columns[metric]
            if best:
                p, t, _ = medians[metric]
            ref = t if best == 'tokio' else (min(p, t) if direction == '<' else max(p, t)) if best is True else p
            bound = max(floor, fraction * ref)
            values = [num(r[arms[2]][metric]) for r in matches] if hard else [c]
            failed |= any(v > bound if direction == '<' else v < bound for v in values)
    return MISS if failed else PASS if enough else OPEN, medians, {h: cols for h, (cols, _) in summary.items()}


def screened(hosts, arms, metrics, valid, *, count, both=False, again=None, repeat=None):
    """The rule of the free runners. Their hosts differ up to twofold, and one of them proves nothing.

    Each control is judged by itself: the ratio of the medians of a host, then the median over the
    hosts. Picking the better control on each host would bias the reference against our arm. Of
    `count` hosts and SCREEN_ROUNDS rounds, 90% and 80% have to be valid, and only the arms of a
    comparison can void it. Without `both` the limit applies to the present core only, and the ratio
    to Tokio is reported. `again` is a repeat of our arm and `repeat` one of the present core."""
    def against(control):
        names = [n for n in (control, arms[2], again, repeat if control == arms[0] else None) if n]
        ratios, same = {}, {}
        for host, rounds in sorted(hosts.items()):
            matches = [row for row in rounds.values() if all(
                a in row and not row[a].get('duplicate') and valid(row[a]) and all(num(row[a].get(m)) for m in metrics)
                for a in names)]
            if 5 * len(matches) >= 4 * SCREEN_ROUNDS:
                middle = {a: {m: median(num(r[a][m]) for r in matches) for m in metrics} for a in names}
                ratios[host] = {m: middle[arms[2]][m] / middle[control][m] for m in metrics}
                same[host] = {(copy, m): middle[copy][m] / middle[arm][m] for copy, arm in ((again, arms[2]), (repeat, control))
                              if copy in names for m in metrics}
        def over(results, key):
            return median(r[key] for r in results.values())
        # A host that left no artifact counts as well.
        if 10 * len(ratios) < 9 * max(count, len(hosts)):
            return OPEN, ratios
        if again and any(abs(over(same, (again, m)) - 1) > .03 for m in metrics):
            return OPEN, ratios
        if repeat in names and any(abs(log(over(same, (repeat, m)))) > abs(log(limit)) for m, (_, limit, _) in metrics.items()):
            return OPEN, ratios  # The present core misses against itself.
        missed = any(over(ratios, m) > limit if direction == '<' else over(ratios, m) < limit
                     for m, (direction, limit, _) in metrics.items())
        return MISS if missed else PASS, ratios

    verdicts, summary = zip(*(against(control) for control in arms[:2]))
    ratios = {m: tuple(median(r[m] for r in one.values()) if one else math.nan for one in summary) for m in metrics}
    return combine(verdicts[:2 if both else 1]), ratios if any(summary) else {}, summary


def agree(a, b, limit):
    return a > 0 and b > 0 and max(a, b) <= limit * min(a, b)


def single_votes(hosts, candidate):
    """Compare two repeats per runtime; disagreement is not a CPU exclusion."""
    arms = ('ritsu', REPEAT, candidate, f'{candidate}@again')
    limit = SLOWER[1]
    results, votes = {}, []
    for host, rounds in sorted(hosts.items()):
        valid = [{a: num(r['p99_us']) for a, r in row.items() if a in arms and not r.get('duplicate')
                  and small_load_ok(r, burst=False) and num(r.get('p99_us'))} for row in rounds.values()]
        common = [row for row in valid if len(row) == len(arms)]
        matched = 5 * len(common) >= 4 * SCREEN_ROUNDS
        columns = tuple(median(values) if (values := [r[a] for r in (common if matched else valid) if a in r])
                        else None for a in arms)
        p, pp, c, cc = columns
        ratio = None
        if not matched:
            reason = 'fewer than eight common rounds'
        else:
            disagree = [arm for arm, a, b in (('present', p, pp), ('candidate', c, cc)) if not agree(a, b, limit)]
            reason = ' / '.join(disagree) + ' duplicate disagrees' if disagree else 'votes'
            if not disagree:
                ratio = (c + cc) / (p + pp)
                votes.append(ratio)
        results[host] = columns, len(common), reason, ratio
    if len(results) > SINGLE_MAX_HOSTS or any(not 1 <= h <= SINGLE_MAX_HOSTS for h in results) or len(votes) < SINGLE_VOTES:
        return OPEN, results
    return (PASS if median(votes) <= limit else MISS), results


class Evidence:
    depth_arms = DEPTH_ARMS

    def __init__(self, roots, revision, candidate=CANDIDATE, *, single_slots=None):
        self.revision = revision
        self.candidate = candidate
        self.layout = CANDIDATES[candidate]
        self.arms = (*CONTROLS, self.candidate)
        self.samples = defaultdict(lambda: defaultdict(lambda: defaultdict(dict)))
        self.single_models = defaultdict(dict)
        self.single_slots = single_slots or {}
        self.restart_models = defaultdict(dict)
        self.unresolved_models = []
        self.stable_confirmation = False
        self.census = defaultdict(lambda: defaultdict(lambda: defaultdict(lambda: defaultdict(list))))
        self.counts, self.wakes, self.soaks, self.arrival, self.review, self.notes = [], defaultdict(list), [], {}, {}, []
        files = set()
        for root in roots:
            found = {p.resolve() for p in root.rglob('*') if p.is_file()}
            if not found:
                self.notes.append(f'{root.name}: no artifact files')
            files.update(found)
        for p in sorted(files):
            try:
                self.ingest(p)
            except (KeyError, ValueError, OSError, TypeError) as e:
                self.notes.append(f'{p.parent.name}/{p.name}: invalid artifact ({e})')

    def atomic_receipt(self, path):
        data = json_file(path.with_name(ATOMIC_RECEIPT))
        if not isinstance(data, dict):
            raise ValueError('invalid ARM64 atomic receipt')
        return data

    def environment(self, path):
        env = path.with_name('environment.txt')
        if not env.is_file():
            return None, None
        text = env.read_text()
        arch = next((a for a in ARCHES if re.search(rf'(?m)^host: {a}-unknown-linux-gnu$', text)), None)
        release = ARM_RUST if arch == 'aarch64' else X64_RUST
        pinned = f'release: {release}' in text.splitlines() and (arch != 'aarch64' or self.atomic_receipt(path).get('channel') != 'stable')
        return text.splitlines()[0] if pinned else None, arch

    def atomics(self, path, arch, arms, channel=ARM_RUST):
        if arch != 'aarch64':
            return
        data = self.atomic_receipt(path)
        require_atomics(data, self.revision, channel, arms)
        env = path.with_name('environment.txt')
        if env.is_file() and not set(data['rustc'].splitlines()) <= set(env.read_text().splitlines()):
            raise ValueError('environment and ARM64 atomic receipt disagree')
        self.notes.append(f'{path.parent.name}/{path.name}: {channel} '
                          f'{next(iter(data["arms"].values()))["mode"]}; '
                          f'{next(line for line in data["rustc"].splitlines() if line.startswith("release: "))}')

    def confirm_stable(self, path, meta, rows, arms):
        expected = (*self.arms, REPEAT, f'{self.candidate}@again')
        if (path.stem != 'any' or meta.get('group') != 'any' or set(arms) != set(expected)
                or int(meta['workers']) != 2 or int(meta['rounds']) != SCREEN_ROUNDS or int(meta['window']) != 10000
                or meta['only'] != 'single-5000(-64)?'
                or json_file(path.with_name('placement.json')).get('physical_disjoint') is not True):
            return
        self.atomics(path, 'aarch64', [f'server/{arm}' for arm in arms], 'stable')
        data = self.atomic_receipt(path)
        env = path.with_name('environment.txt').read_text().splitlines()
        if not env or env[0] != self.revision or not set(data['rustc'].splitlines()) <= set(env):
            raise ValueError('stable environment and atomic receipt differ')
        cells = defaultdict(lambda: {'isolated': True})
        for row in rows:
            data = cells[row['scenario'], row['runtime'], int(row['round'])]
            metric = row['metric']
            if metric in data:
                data['duplicate'] = True
            data[metric] = row['value']
        medians = {}
        for scene in SINGLE_CELLS:
            paired = [[cells[scene, arm, rnd] for arm in arms] for rnd in range(SCREEN_ROUNDS)]
            good = [r for r in paired if all(not cell.get('duplicate') and small_load_ok(cell, burst=False)
                                            and has(cell, 'p99_us') and num(cell['p99_us']) > 0 for cell in r)]
            if 5 * len(good) < 4 * SCREEN_ROUNDS:
                return
            medians.update({(scene, arm): median(num(cell['p99_us']) for cell in values)
                            for arm, values in zip(arms, zip(*good, strict=True), strict=True)})
        self.stable_confirmation = True
        for scene in SINGLE_CELLS:
            self.notes.append(f'current stable {scene} p99 (µs), not a pinned vote: ' + ', '.join(
                f'{arm} {medians[scene, arm]:.4g}' for arm in arms))

    def provenance(self, path, revision, detail):
        self.notes.append(f'{path.parent.name}/{path.name}: {detail}; '
                          f'{"exact revision" if revision == self.revision else "not this revision"}')
        return revision == self.revision

    def series(self, key, host, rnd, arm):
        return self.samples[key][host][rnd].setdefault(arm, {})

    def ingest(self, path):
        name = path.name
        if name == 'baseline-build.json':
            meta = json_file(path)
            if self.restart_receipt(meta):
                sha, arch = self.environment(path)
                if sha == self.revision and arch:
                    model = re.search(r'(?m)^Model name:[ \t]*(.+)$', path.with_name('environment.txt').read_text())
                    hosts = self.restart_models['restart', arch, 2, meta['only']]
                    slot = int(meta['host'])
                    hosts[slot] = None if slot in hosts or not model else model[1].strip()
            elif (meta.get('group') == 'any' and int(meta['workers']) == 2 and int(meta['rounds']) == SCREEN_ROUNDS
                    and int(meta['window']) == 10000 and set(meta['runtimes'].split(',')) ==
                    {*self.arms, REPEAT, f'{self.candidate}@again'}):
                sha, arch = self.environment(path)
                if sha == self.revision and arch:
                    # A receipt without complete measurements is still a host.
                    model = re.search(r'(?m)^Model name:\s*(.+)$', path.with_name('environment.txt').read_text())
                    for scene in SINGLE_CELLS:
                        if re.fullmatch(meta['only'], scene):
                            hosts = self.single_models['any', arch, 2, scene]
                            slot = int(meta['host'])
                            hosts[slot] = None if slot in hosts else model[1].strip() if model else 'unknown model'
        elif name in ('any.csv', 'micro.csv', 'swap.csv', 'quota.csv', 'busy-trace.csv', 'quota-trace.csv'):
            sha, arch = self.environment(path)
            meta = json_file(path.with_name('baseline-build.json'))
            rows = list(csv_rows(path))
            if arch == 'aarch64' and self.atomic_receipt(path).get('channel') == 'stable':
                self.confirm_stable(path, meta, rows, meta['runtimes'].split(','))
                return
            if not self.provenance(path, sha, f'{len(rows)} baseline rows, {arch or "unknown arch"}') or not arch or not meta:
                return
            group = path.stem
            rounds = int(meta['rounds'])
            arms = tuple(meta['runtimes'].split(','))
            depth = group == 'any' and arms == self.depth_arms
            confirmation = group == 'any' and arms == CONFIRMATION_ARMS and rounds == 8
            single_repeats = group == 'any' and rounds == SCREEN_ROUNDS and set(arms) == {*self.arms, REPEAT, f'{self.candidate}@again'}
            restarts = group == 'any' and self.restart_receipt(meta)
            if (group in ('busy-trace', 'quota-trace') or meta['group'] != group or rounds < 5
                    or (not (depth or confirmation or single_repeats or restarts) and
                        not set(CONTROLS) < set(arms) <= {*ARMS, *([REPEAT] if group == 'quota' else [])})):
                return  # Never use traced or smoke timing as uninstrumented evidence.
            self.atomics(path, arch, [f'{kind}/{arm}' for kind in receipt_kinds(group, meta.get('only', '.*'))
                                      for arm in arms if arm != 'go'])
            width, host = int(meta['workers']), int(meta['host'])
            if not restarts and group != 'micro' and int(meta['window']) != 10000:
                return
            placement = json_file(path.with_name('placement.json'))
            isolated = placement.get('physical_disjoint') is True
            if depth:
                if width != 1 or rounds != SCREEN_ROUNDS:
                    return
                isolated &= len(placement.get('server', [])) == width and len(placement.get('client', [])) == 2
            for row in rows:
                rnd, arm, metric = int(row['round']), row['runtime'], row['metric']
                if not 0 <= rnd < rounds or arm not in arms:
                    continue
                if single_repeats and (width != 2 or row['scenario'] not in SINGLE_CELLS or not re.fullmatch(meta['only'], row['scenario'])):
                    continue
                if restarts and row['scenario'] != meta['only']:
                    continue
                screen = 'restart' if restarts else 'depth' if depth else 'confirmation' if confirmation else group
                data = self.series((screen, arch, width, row['scenario']), host, rnd, arm)
                if metric in data:
                    data['duplicate'] = True
                data[metric] = row['value']
                data['isolated'] = isolated
        elif name in ('protocol-cells.csv', 'memory.jsonl', 'overload.jsonl'):
            protocol = name.endswith('.csv')
            meta = json_file(path.with_name('protocol-build.json' if protocol else 'census-build.json'))
            if not meta:  # The older overload screen has a different raw format.
                if name == 'overload.jsonl':
                    rows = [json.loads(line) for line in path.read_text().splitlines()]
                    sha, arch = self.environment(path)
                    build = json_file(path.with_name('baseline-build.json'))
                    if (self.provenance(path, sha, f'{len(rows)} arrival-rate rows') and arch and
                            set(build.get('runtimes', '').split(',')) == set(self.arms)):
                        self.atomics(path, arch, self.arms)
                        by_arm = {r['arm']: r for r in rows}
                        if set(by_arm) == {'new', 'present', 'tokio'} and len(rows) == 3:
                            self.arrival[arch] = arrival_screen(by_arm)
                return
            rows = list(csv_rows(path)) if protocol else [json.loads(line) for line in path.read_text().splitlines()]
            if not self.provenance(path, meta.get('candidate'), f'{len(rows)} service rows, {meta.get("arch")}'):
                return
            if (meta.get('mode') != 'prototype' or meta.get('layout') != self.layout
                    or meta.get('present') != self.revision or meta.get('smoke') or meta.get('calibration')
                    or meta.get('arch') not in ARCHES
                    or meta.get('toolchain') != (ARM_RUST if meta.get('arch') == 'aarch64' else X64_RUST) or int(meta['rounds']) < 5
                    or not meta.get('server_cpus') or not meta.get('client_cpu')
                    or {meta['client_cpu'], meta.get('second_client_cpu')} & set(meta['server_cpus'].split(','))):
                return
            self.atomics(path, meta['arch'], PROTOCOL_ARMS)
            if not protocol:
                if meta.get('cycles') != (OVERLOAD_CYCLES if path.stem == 'overload' else MEMORY_CYCLES):
                    raise ValueError('census has another number of cycles')
                if path.stem == 'overload':
                    control = path.with_name('overload-leak-control.jsonl')
                    planted = [json.loads(line) for line in control.read_text().splitlines()]
                    if {r['plant'] for r in planted if 'expected_failure' in r} != {'plant-census-leak', 'plant-foreign-leak'}:
                        raise ValueError('the planted leaks were not both rejected')
                    if any(not has(r, *OVERLOAD_MEMORY) for r in rows if r.get('phase') == 'cycle-end'):
                        raise ValueError('a full drain lacks a memory reading')
            for row in rows:
                host, rnd, arm = int(meta['host']), int(row['round']), row['arm']
                if int(row['host']) != host or not 1 <= rnd <= int(meta['rounds']) or arm not in SERVICE_ARMS:
                    raise ValueError('row does not match its service job')
                if protocol:
                    key = ('protocol', meta['arch'], int(meta['workers']), (row['protocol'], row['cell'], row['load']))
                    data = self.series(key, host, rnd, arm)
                    if data:
                        data['duplicate'] = True
                    else:
                        data.update(row)
                else:
                    key = (path.stem, meta['arch'], int(row['workers']), row['protocol'], int(row['n']))
                    self.census[key][host][rnd][arm].append(row)
        elif name == 'samples.csv' and path.with_name('machine.json').is_file():
            meta = json_file(path.with_name('machine.json'))
            rows = list(csv_rows(path))
            if not rows or 'cell' not in rows[0] or meta.get('arm') != self.candidate:
                return
            arch = {'aarch64': 'arm64', 'x86_64': 'x64'}.get(meta.get('arch'))
            if (not self.provenance(path, meta.get('commit'), f'{len(rows)} busy rows, {arch}') or not arch
                    or meta.get('shared') is not False or meta.get('pilot') is True
                    or meta.get('toolchain') != (ARM_RUST if arch == 'aarch64' else X64_RUST)):
                return
            if arch == 'aarch64':
                arms = {f'{"bench" if row["cell"] == "spawn and join, every worker" else "server"}/{row["runtime"]}'
                        for row in rows if row['round'].isdigit()}
                self.atomics(path, arch, arms | {f'server/{arm}' for arm in meta['arms']} |
                             {arm for arm in meta['atomic_arms'] if arm.startswith('bench/')})
            for row in rows:
                if row['round'].isdigit():
                    data = self.series(('spread', arch, int(row['workers']), row['cell']), path.parent.name,
                                       int(row['round']), row['runtime'])
                    metric = row['metric']
                    if metric in data:
                        data['duplicate'] = True
                    data[metric] = row['value']
        elif name in (f'candidate-tests-{self.layout}.txt', 'prototype-counts.csv', 'core-soak.txt'):
            text = path.read_text()
            sha, arch = self.environment(path)
            if not self.provenance(path, sha, f'{len(text.splitlines())} lines, {arch or "unknown arch"}'):
                return
            if name == f'candidate-tests-{self.layout}.txt' and arch and text.endswith('replacement-candidate tests passed\n'):
                for width, kind, lo, hi in re.findall(r'lookout-delivery (1|2|8) (timer|socket) (\d+) (\d+)', text):
                    self.wakes[arch, width, kind].append((int(lo), int(hi)))
            elif name == 'core-soak.txt':
                env = path.with_name('environment.txt').read_text()
                arm = self.candidate.removeprefix('proto-')
                if f'arm={arm}' in env.splitlines():
                    self.soaks.append((text, env))
            elif name == 'prototype-counts.csv':
                self.counts += [num(row['value']) for row in csv_rows(path)
                                if row['runtime'] == self.candidate and row['metric'] == 'sleeping_task/worker/trivial/bytes']
        elif name == 'replacement-review.json':
            review = json_file(path)
            if review.get('layout') == self.layout and self.provenance(path, review.get('revision'), 'reviewed evidence'):
                for gate, item in review.get('gates', {}).items():
                    if item.get('status') in (PASS, MISS) and item.get('evidence'):
                        value = item['status'] if gate not in self.review else combine((self.review[gate], item['status']))
                        self.review[gate] = value

    def get_review(self, *names):
        return combine(self.review.get(n, OPEN) for n in names)

    def cell(self, key, metrics, valid, *, arms=None, **kwargs):
        status, medians, hosts = paired(self.samples.get(key, {}), arms or self.arms, metrics, valid, **kwargs)
        if medians:
            print(f'# {key}: {status}, {len(hosts)} qualified hosts; medians present/Tokio/candidate:')
            for label, columns in [*hosts.items(), ('all', medians)]:
                values = ', '.join(f'{m} ' + '/'.join(f'{v:.4g}' for v in vals) for m, vals in columns.items())
                print(f'#   {label}: {values}')
        return status

    def restart_arms(self):
        return ('ritsu', REPEAT, self.candidate, f'{self.candidate}@again')

    def restart_receipt(self, meta):
        return (meta.get('group') == 'any' and int(meta['workers']) == 2 and int(meta['window']) == WINDOW_MS
                and int(meta['rounds']) == RESTART_ROUNDS and meta['only'] in SINGLE_CELLS
                and tuple(meta['runtimes'].split(',')) == self.restart_arms())

    def confirm_restarts(self, key, model):
        restart = ('restart', *key[1:])
        hosts = []
        arms = self.restart_arms()
        for h, cpu in sorted(self.restart_models.get(restart, {}).items()):
            if cpu != model:
                continue
            matched = [row for _, row in sorted(self.samples.get(restart, {}).get(h, {}).items()) if all(
                a in row and not row[a].get('duplicate') and small_load_ok(row[a], False) and num(row[a].get('p99_us'))
                for a in arms)]
            print(f'#   restart confirmation {model}, host {h}: {len(matched)} valid restart blocks')
            if len(matched) >= MIN_ROUNDS:
                hosts.append(tuple([num(r[a]['p99_us']) for r in matched[:MIN_ROUNDS]] for a in arms))
        if len(hosts) < MIN_HOSTS:
            print(f'#   {model}: confirmation pending ({len(hosts)}/{MIN_HOSTS} matching hosts)')
            return OPEN
        status, ratio, shares = assess(hosts)
        pct = ' / '.join(f'{share:.2%}' for share in shares)
        print(f'#   {model}: {status}; median ratio {ratio:.3f}; slow restart shares P/P-repeat/C/C-repeat {pct}')
        if status == 'unresolved':
            self.unresolved_models.append((key[1], key[3], model))
            print(f'#   CONDITIONAL ONLY: {key[1]} {key[3]} {model} unresolved; integrator must take it to the owner.')
            return PASS  # The voting screen must still pass; this CPU is expressly not cleared.
        return status

    def single_p99(self, key):
        samples = self.samples.get(key, {})
        models = self.single_models.get(key, {})
        last = max((*samples, *models, self.single_slots.get(key, STAGE1_HOSTS)))
        # Do not allocate from arbitrary receipt host numbers above the cap.
        slots = sorted(set(range(1, min(last, SINGLE_MAX_HOSTS) + 1)).union(samples, models))
        status, report = single_votes({h: samples.get(h, {}) if models.get(h, '') is not None else {} for h in slots},
                                      self.candidate)
        votes = [ratio for _, _, _, ratio in report.values() if ratio is not None]
        score = f'; median {median(votes):.3f}× present' if votes else ''
        print(f'# {key}: {status}, {len(votes)}/{SINGLE_VOTES} required p99 votes from {len(slots)} slots{score}')
        for h, (columns, common, reason, ratio) in report.items():
            numbers = ' / '.join('—' if n is None else f'{n:.3f}' for n in columns)
            result = f'{ratio:.3f}× present' if ratio is not None else f'no vote: {reason}'
            model = models.get(h, 'no CPU model receipt') or 'multiple receipts for this slot'
            print(f'#   host {h} ({model}): present/repeat/candidate/repeat p99 µs '
                  f'{numbers}; {common} common rounds; {result}')
        excluded = {models.get(h) for h, (_, _, _, ratio) in report.items() if ratio is None}
        # A missing or unknown CPU cannot be turned into a named exception.
        results = [status]
        for model in sorted(excluded - {None, 'unknown model'}):
            results.append(self.confirm_restarts(key, model))
        if excluded & {None, 'unknown model'}:
            print('#   Unidentified non-voter receipt: confirmation pending until its CPU is known.')
            results.append(OPEN)
        return combine(results)

    def screen(self, key, metrics, valid, *, count=STAGE2_HOSTS, arms=None, **kwargs):
        # Failed single-arrival jobs still count toward the usual CPU evidence floor.
        roster = self.single_models.get(key, {})
        count = max(count, max(roster, default=0), self.single_slots.get(key, 0))
        samples = {h: rounds for h, rounds in self.samples.get(key, {}).items() if roster.get(h, '') is not None}
        status, ratios, hosts = screened(samples, arms or self.arms, metrics, valid, count=count, **kwargs)
        if ratios:
            print(f'# {key}: {status}, {len(hosts[0])}/{len(hosts[1])} valid hosts of {count}; candidate to present/Tokio, median and range:')
            for m, limit in metrics.items():
                each = [[c[m] for c in one.values()] or [math.nan] for one in hosts]
                over = [sum(r > limit[1] if limit[0] == '<' else r < limit[1] for r in e) for e in each]
                print(f'#   {m}: ' + ' / '.join(f'{r:.3f} ({min(e):.3f}-{max(e):.3f})' for r, e in zip(ratios[m], each))
                      + f', limit {limit[0]} {limit[1]}, {over[0]}/{over[1]} hosts outside it')
        return status

    def help(self, key):
        """The help probe under a CPU shortage. The present core gives no help, so a comparison is not enough."""
        hosts, arm = self.samples.get(key, {}), self.candidate
        if any(num(r.get(arm, {}).get('lost')) for rounds in hosts.values() for r in rounds.values()):
            print(f'# {key}: the candidate left a task behind')
            return MISS

        def valid(row):
            return (row.get('isolated') and num(row.get('blocks')) == HELP_BLOCKS and num(row.get('per_second'))
                    and (key[3] != 'help-half-cpu' or num(row.get('throttled_us')))
                    and ('plant_held_us' not in row or num(row['plant_held_us']) >= PLANT_HELD_US))

        compared = self.screen(key, dict(p99_us=SLOWER, cpu_us=SLOWER, per_second=FEWER), valid, repeat=REPEAT)
        held = [[num(r[arm]['held_p99_us']) for r in rounds.values()
                 if arm in r and not r[arm].get('duplicate') and has(r[arm], 'held_p99_us', 'plant_held_us') and valid(r[arm])]
                for rounds in hosts.values()]
        held = [median(h) for h in held if 5 * len(h) >= 4 * SCREEN_ROUNDS]
        if 10 * len(held) < 9 * max(STAGE2_HOSTS, len(hosts)):
            return combine((compared, OPEN))
        print(f'#   held p99 {median(held):.0f} us ({min(held):.0f}-{max(held):.0f}), limit < {HELD_P99_US}')
        return combine((compared, MISS if median(held) > HELD_P99_US else PASS))

    def lifecycle(self, key):
        status = self.cell(key, {}, lambda r: has(r, 'cycles', 'start_p99_us', 'start_max_us', 'shutdown_p99_us', 'shutdown_max_us')
                           and num(r['cycles']) == 100)
        if status != PASS:
            return status
        hosts = [median(num(r[self.candidate]['shutdown_p99_us']) for r in rounds.values()
                        if has(r.get(self.candidate, {}), 'shutdown_p99_us')) for rounds in self.samples[key].values()]
        print(f'# {key}: shutdown p99 {median(hosts):.0f} us ({min(hosts):.0f}-{max(hosts):.0f}), limit {SHUTDOWN_P99_US}')
        return MISS if median(hosts) > SHUTDOWN_P99_US else PASS

    def census_cell(self, key, phases, valid):
        hosts = self.census.get(key, {})
        complete, failed = 0, False
        for rounds in hosts.values():
            n = 0
            for arms in rounds.values():
                candidate = arms.get('candidate', [])
                failed |= any('failure' in r or num(r.get('errors')) not in (None, 0) for r in candidate)
                if all(Counter(r.get('phase') for r in arms.get(arm, [])) == phases for arm in SERVICE_ARMS):
                    failed |= not valid(candidate)
                    n += 1
            complete += n >= 5
        return MISS if failed else PASS if len(hosts) >= 3 and complete == len(hosts) else OPEN


def checked_protocol(row):
    return (row.get('valid') == '1' and row.get('errors') == '0' and not row.get('failure') and
            has(row, 'requests', 'client_cpu', 'lag99_ns') and num(row['requests']) > 0 and
            num(row['client_cpu']) <= .9 and num(row['lag99_ns']) <= 100000)


def protocol_metrics(cell):
    metrics = dict(cpu_ns_per_request=SLOWER, p99_ns=SLOWER, rps=FEWER, upload_Bps=FEWER, download_Bps=FEWER)
    if cell == 'fresh':
        metrics |= dict(accepted_per_s=FEWER, replied_connections_per_s=FEWER)
    return metrics


def load_ok(row, *, spinning=False, tail=False, quota=False, paced=True):
    if not row.get('isolated') or not has(row, 'replies', 'max_us') or not num(row['replies']):
        return False
    if not spinning and (not has(row, 'client_cpus') or num(row['client_cpus']) > .9):
        return False
    if paced and (not has(row, 'client_lag_us') or num(row['client_lag_us']) > 100):
        return False
    if tail and (not has(row, 'latency_samples') or num(row['latency_samples']) < 100000):
        return False
    return not quota or (has(row, 'nr_throttled', 'nr_periods', 'throttled_usec') and num(row['nr_throttled']) > 0)


def small_load_ok(row, burst):
    return (load_ok(row, spinning=True) and has(row, 'near', 'per_second') and
            4950 <= num(row['per_second']) <= 5050 and (num(row['near']) >= .75 if burst else num(row['near']) <= .05))


def arrival_screen(by_arm):
    if any(len(arm.get('trials', [])) != 3 or {trial.get('factor') for trial in arm['trials']} != {1.2, 2, 10}
           or any(trial.get('void') is not False for trial in arm['trials']) or arm.get('storm', {}).get('void') is not False
           for arm in by_arm.values()):
        return OPEN
    row = by_arm['new']
    return PASS if (row.get('returned') is True and row.get('storm_complete') is True and all(
        has(t, 'recovered_s') and num(t['recovered_s']) <= 20 and num(t['high']['outcomes'].get('busy'))
        for t in row['trials'])) else MISS


def drains(rows, memory):
    ends = [r for r in rows if r['phase'] == ('drained' if memory else 'cycle-end')]
    if len(ends) != (MEMORY_CYCLES if memory else OVERLOAD_CYCLES):
        return False
    if any(not has(r, 'rss_bytes', 'sockets', 'descriptors') or
           any(r.get(k) != 0 for k in ('errors', 'tasks', 'timers', 'charged')) or
           r.get('accepted') != r.get('closed') for r in ends):
        return False
    empty = next(r for r in rows if r['phase'] == 'empty')
    if len({r['descriptors'] for r in ends}) != 1 or any(r['sockets'] != empty.get('sockets') for r in ends):
        return False
    if memory:
        return all(has(r, 'sockets', 'tasks') and r['sockets'] == empty['sockets'] + r['n']
                   and r['tasks'] >= r['n'] for r in rows if r['phase'] in ('idle', 'warm'))
    peaks = (r for r in rows if r['phase'] == 'peak')
    recovery = [num(r.get('recovery_seconds')) for r in rows if r['phase'] == 'recovery']
    try:  # The rules of the harness, on the raw rows.
        for row in ends[1:]:
            check_live(ends[0], row)
        check_rss('server', [r['rss_bytes'] for r in ends], [r['free_bytes'] for r in ends])
        check_rss('client', [r['client_rss_bytes'] for r in ends], [0] * len(ends))
    except (LiveGrowth, HeldGrowth):
        return False
    return (len(recovery) == OVERLOAD_CYCLES and
            all(r is not None and r <= 20 for r in recovery) and
            all(r.get('timers') == 2 and r.get('charged') == 16 * 2**20 and r.get('tasks') == 10 for r in peaks) and
            all(r.get('deadlines') == 2 * r['cycle'] and r.get('refused') == (r['n'] - 10) * r['cycle'] for r in ends))


def confirmation_help(e, scene):
    """Each host supplies a same-layout predecessor and a fixed-patrol reference."""
    fixed, before, now = CONFIRMATION_FIXED, f'{e.candidate}+{CONFIRMATION_BASE}', e.candidate
    metrics = ('p50_us', 'p99_us', 'p999_us')
    series = scene == 'blocked-worker-series'
    results = []
    for arch in ARCHES:
        hosts = e.samples.get(('confirmation', arch, 2, scene), {})
        if len(hosts) < 3:
            results.append(OPEN)
        for host, rounds in sorted(hosts.items()):
            counting = rounds.get(0, {})  # Independent counter window in the raw artifact.
            def attribution(arm):
                row = counting.get(arm, {})
                active, other = ('patrol_fraction', 'call_fraction') if arm == fixed else ('call_fraction', 'patrol_fraction')
                return (row.get('isolated') and not row.get('duplicate') and has(row, active, other)
                        and .98 <= num(row[active]) <= 1 and num(row[other]) <= .02)

            def timing(row):
                return (row.get('isolated') and not row.get('duplicate') and has(row, *metrics)
                        and 0 < num(row[metrics[0]]) <= num(row[metrics[1]]) <= num(row[metrics[2]]))

            valid = [r for r in rounds.values() if all(timing(r.get(a, {})) for a in (fixed, before, now))]
            if len(valid) < 3 or not all(attribution(a) for a in (fixed, before, now)):
                results.append(OPEN)
                continue
            p99 = median(num(r[now]['p99_us']) for r in valid)
            ratios = [median(num(r[now]['p99_us']) / num(r[a]['p99_us']) for r in valid) for a in (fixed, before)]
            failed = p99 > (1500 if series else 12000) or (series and max(ratios) > 2)
            results.append(MISS if failed else PASS)
            values = ', '.join('/'.join(f'{median(num(r[a][m]) for r in valid):.4g}' for m in metrics)
                               for a in (fixed, before, now))
            print(f'# {scene} {arch} host {host}: fixed, predecessor, candidate p50/p99/p99.9 (µs): {values}; '
                  f'p99 ratios to fixed and predecessor {ratios[0]:.3f}/{ratios[1]:.3f}')
    return combine(results)


def busy(row):
    return (num(row.get('counts')) == 1 and
            has(row, 'client_busiest', 'client_lag_us', 'max_us', 'fewest_of_a_connection') and
            num(row['client_busiest']) <= .9 and num(row['client_lag_us']) <= 100 and
            num(row['fewest_of_a_connection']) > 0)


def depth_ok(row):
    return (busy(row) and row.get('isolated') and 0 < num(row['client_busiest']) < .9
            and has(row, 'busy_workers') and num(row['busy_workers']) >= .9)


def judge(e):
    slower, fewer = SLOWER, FEWER
    best_p99 = {'p99_us': ('<', 1.03, 0)}
    best_cpu = {'cpu_us': ('<', 1.03, 0)}
    best_rate = {'per_second': ('>', .97, 0)}
    cases = [('spread', 'arm64', w, 'closed, 1,000') for w in (8, 12)]
    conditions = [
        ('1 p99 at 8 and 12 busy workers', combine(e.cell(k, best_p99, busy, best=True, again=f'{e.candidate}@h32') for k in cases)),
        ('2 CPU/reply, bursts and single arrivals', combine(e.screen(
            ('any', a, 2, case), best_cpu, lambda row: small_load_ok(row, case.startswith('burst')),
            count=STAGE1_HOSTS, both=True)
            for a in ARCHES for case in ('burst-5000', 'burst-5000-64', 'single-5000', 'single-5000-64'))),
        ('3 busy throughput, including one accept task', combine(e.cell(k, best_rate, busy, best=b, again=f'{e.candidate}@h32')
                                                                 for k in cases for b in (True, 'tokio'))),
    ]
    wakes = [e.wakes.get(k, []) for k in itertools.product(ARCHES, ('1', '2', '8'), ('socket', 'timer'))]
    wake_status = combine(MISS if any(lo > 20_000_000 for lo, _ in rows) else
                          PASS if rows and all(0 <= lo <= hi <= 20_000_000 for lo, hi in rows) else OPEN for rows in wakes)
    soak = combine(MISS if re.search(r'(?m)^(LEFT |MEMORY |HANG:|SHUTDOWN:)', text) else
                   PASS if 'ended without a finding' in text and
                   max(map(int, re.findall(r'(?m)^(\d+)s seed=', text)), default=0) >= 9000 else OPEN
                   for text, env in e.soaks if 'seconds=9000\n' in env)
    conditions += [('4 socket and timer help within 20 ms', wake_status),
                   ('5 shutdown proof and long soak', combine((soak, e.get_review('shutdown-proof', 'public-endurance')))),
                   ('6 security, limits, tests and Miri', e.get_review('runtime-audit', 'protocol-audit', 'security-replay', 'miri'))]

    def protocol(arch, kind, cell, load):
        # Hosts may have one or two physical server cores. Do not combine different widths.
        metrics = protocol_metrics(cell)
        keys = [('protocol', arch, w, (kind, cell, load)) for w in (1, 2)]
        statuses = []
        for k in keys:
            if k in e.samples:
                failed = any(num(r.get('candidate', {}).get('errors')) not in (None, 0)
                             for host in e.samples[k].values() for r in host.values())
                statuses.append(MISS if failed else e.screen(k, metrics, checked_protocol, arms=SERVICE_ARMS))
        return combine(statuses)

    protocols = combine(protocol(*k) for k in itertools.product(ARCHES, SHIPPED, CELLS, ('closed', 'paced')))
    tail = combine(e.screen(('any', a, 2, case[0]), {'p999_us': slower}, lambda r: load_ok(r, spinning=True, tail=True),
                            count=TAIL_BUSY_HOSTS if case[0] == 'tail-busy' else STAGE2_HOSTS)
                   for a in ARCHES for case in TAILS)
    bursts = combine(e.screen(('swap', a, 2, 'burst-after-rest'), {'burst_last_p99_us': slower},
                            lambda r: r.get('isolated') and has(r, 'burst_send_p99_us', 'burst_first_p99_us', 'burst_max_us',
                                                               'replies', 'client_cpu_share') and num(r['replies']) == 800
                            and num(r['burst_send_p99_us']) < 1000 and num(r['client_cpu_share']) <= .9) for a in ARCHES)
    quota = combine(e.screen(('quota', a, 2, scene), dict(p99_us=slower, p999_us=slower, cpu_us=slower, per_second=fewer),
                           lambda r: load_ok(r, spinning=True, quota=scene == 'quota-half-cpu'), repeat=REPEAT)
                    for a in ARCHES for scene in ('quota-one-cpu', 'quota-half-cpu'))
    crowded = combine(e.screen(('quota', a, 2, 'quota-two-cpus'), dict(p99_us=slower), lambda r: load_ok(r, spinning=True), repeat=REPEAT)
                      for a in ARCHES)
    helped = combine(e.help(('quota', a, 2, scene)) for a in ARCHES for scene in ('help-one-cpu', 'help-half-cpu'))
    print('# Reported only: help without a timer or socket in use. Its clock is read every 32 turns, so 3 ms does not apply.')
    for a in ARCHES:
        e.help(('quota', a, 2, 'help-one-cpu-bare'))
    idle = combine(e.cell(('swap', a, w, scene),
                          {'cpu_ms_per_second': ('<', 1.1, 1), 'activations_per_second': ('<', 1.1, 2)},
                          lambda r: has(r, 'voluntary_per_second', 'registered') and
                          num(r['registered']) == (0 if scene == 'idle-empty' else 64), hard=True)
                   for a, w, scene in itertools.product(ARCHES, (2, 8), ('idle-empty', 'idle-sockets-and-timers')))
    memory = combine(e.census_cell(('memory', a, w, kind, n), Counter(empty=1, idle=2, warm=2, drained=2),
                                   lambda rows: drains(rows, memory=True)) for a, w, kind, n in
                     itertools.product(ARCHES, (2, 8), ('h1', 'h1-tls', 'ws', 'h2'), (0, 1000, 5000)))
    heap = combine(MISS if n > 256 else PASS for n in e.counts if n is not None)
    overload = combine(e.census_cell(('overload', a, 2, 'h1', n),
                                     Counter({'empty': 1, 'recovered-window': 2 * OVERLOAD_CYCLES} | dict.fromkeys(
                                         ('peak', 'await-deadlines', 'drained', 'recovery', 'cycle-end'),
                                         OVERLOAD_CYCLES)), lambda rows: drains(rows, memory=False))
                       for a, n in itertools.product(ARCHES, (12, 20, 100)))
    print('# Diagnostic only: peak free allocator pages under overload, MiB per round, median/maximum.')
    for a, n in itertools.product(ARCHES, (12, 20, 100)):
        for host, rounds in sorted(e.census.get(('overload', a, 2, 'h1', n), {}).items()):
            peaks = {arm: [max(r['free_bytes'] for r in arms[arm] if r['phase'] == 'cycle-end') / 2**20
                           for arms in rounds.values() if any(r.get('phase') == 'cycle-end' for r in arms.get(arm, []))]
                     for arm in SERVICE_ARMS}
            print(f'#   {a} host {host} offered {n}: ' + ', '.join(
                f'{arm} {median(v):.1f}/{max(v):.1f}' for arm, v in peaks.items() if v))
    lifecycle = combine(e.lifecycle(('swap', a, w, 'lifecycle')) for a, w in itertools.product(ARCHES, (2, 8)))
    print('# Diagnostic only: ordinary busy/mixed traffic and blocked-worker help on two free CPUs.')
    for a, scene in itertools.product(ARCHES, ('busy-worker', 'busy-worker-paced', 'blocked-worker')):
        paced = scene == 'busy-worker-paced'
        e.cell(('any', a, 2, scene), dict(p99_us=slower, cpu_us=slower),
               lambda row: load_ok(row, spinning=paced, paced=paced))
    for a, scene in itertools.product(ARCHES, ('blocked-worker-first', 'blocked-worker-series')):
        for host, rounds in sorted(e.samples.get(('any', a, 2, scene), {}).items()):
            rows = [rnd.get(e.candidate, {}) for rnd in rounds.values()]
            p99s = [num(r['p99_us']) for r in rows if not r.get('duplicate') and has(r, 'p99_us')]
            attributed = [num(r['call_fraction']) for r in rows if has(r, 'call_fraction', 'patrol_fraction')
                          and num(r['patrol_fraction']) <= .02 and .98 <= num(r['call_fraction']) <= 1]
            observed = (f'{median(p99s):.4g} us p99, {attributed[0]:.0%} call attribution'
                        if len(p99s) >= 5 and len(attributed) == 1 and all(r.get('isolated') for r in rows) else OPEN)
            print(f'#   {a} host {host} {scene}: {observed}')
    for a, (case, *_) in itertools.product(ARCHES, MICRO):
        if case.startswith(('spawn-', 'ping-pong-', 'channel-')):
            e.cell(('micro', a, 2, case), {'ns': slower}, lambda r: True)  # Report-only timings.
    depth = combine(e.screen(('depth', a, 1, scene), DEPTH_METRICS, depth_ok,
                            count=STAGE1_HOSTS, both=True, again=f'{e.candidate}@h32')
                    for a, scene in itertools.product(ARCHES, DEPTH_ONE))
    confirmation_cpu = combine(e.cell(('confirmation', a, 2, case), best_cpu,
                                     lambda row: small_load_ok(row, burst=False), minimum=3,
                                     arms=(f'{e.candidate}+{CONFIRMATION_BASE}', CONFIRMATION_FIXED, e.candidate),
                                     again=f'{e.candidate}@h32')
                               for a, case in itertools.product(ARCHES, ('single-5000', 'single-5000-64')))
    single_p99 = combine(e.single_p99(('any', a, 2, case)) for a in ARCHES for case in SINGLE_CELLS)
    screens = [
        ('1 shipped protocols', combine((protocols, e.get_review('protocol-replay')))),
        ('2 sustained and after-rest tail', combine((tail, bursts))),
        ('3 CPU shortage and comparative help', combine((quota, crowded, helped))),
        ('4 cross-worker primitives', e.get_review('primitive-correctness')),
        ('5 idle-task heap and connection memory', combine((memory, heap, overload))),
        ('6 quiet idle', idle),
        ('7 overload and recovery', combine((overload, *(e.arrival.get(a, OPEN) for a in ARCHES),
                                               e.get_review('overload-replay')))),
        ('8 lifecycle and local work', combine((lifecycle, e.get_review('local-replay')))),
        ('9 native platforms', e.get_review('platforms')),
        ('10 proof/test/security coverage', e.get_review('coverage')),
        ('11 public contract', e.get_review('public-contract')),
        ('12 public rollback', e.get_review('public-rollback')),
        ('Earlier confirmation series p99', confirmation_help(e, 'blocked-worker-series')),
        ('Earlier confirmation guardrails', combine((confirmation_help(e, 'blocked-worker-first'), confirmation_cpu,
                                                       e.get_review('confirmation-counts')))),
        ('Depth calibration before paid runs', depth),
        ('Stage 1 p99 of single arrivals', single_p99),
        ('ARM64 current-stable confirmation (not a pinned vote)', PASS if e.stable_confirmation else OPEN),
    ]
    return conditions, screens


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--revision', required=True)
    parser.add_argument('--single-hosts', action='append', nargs=3, default=[], metavar=('ARCH', 'CELL', 'LAST_SLOT'),
                        help='include dispatched single-arrival slots with no receipt, from the run ledger')
    parser.add_argument('roots', type=Path, nargs='+', help='downloaded artifact directories (keep run directories separate)')
    args = parser.parse_args()
    if not re.fullmatch(r'[0-9a-f]{40}|[0-9a-f]{64}', args.revision) or any(not p.is_dir() for p in args.roots):
        parser.error('use a full checkout revision and existing artifact directories')
    single_slots = {}
    for arch, scene, last in args.single_hosts:
        key = ('any', arch, 2, scene)
        if (arch not in ARCHES or scene not in SINGLE_CELLS or not last.isdecimal()
                or not STAGE1_HOSTS <= int(last) <= SINGLE_MAX_HOSTS or key in single_slots):
            parser.error('--single-hosts needs an architecture, a unique single-arrival cell and a last slot from 10 to 20')
        single_slots[key] = int(last)
    print(f'# Opt-in screen at {args.revision}; not a public-core adoption verdict.')
    print('# Shared is the main candidate and decides. Own queues are an arm of the paid cells at 8 and 12 workers only.')
    print(UNSEEN)
    results, exceptions = [], []
    for candidate in CANDIDATES:
        print(f'\n# {candidate}')
        e = Evidence(args.roots, args.revision, candidate, single_slots=single_slots)
        for note in e.notes or ['No evidence files found.']:
            print(f'# {note}')
        results.append(judge(e))
        exceptions.extend((candidate, *row) for row in e.unresolved_models)
    for title, shared, owned in zip(('Condition (task-core.md)', 'Screen (task-core-swap-checks.md)'), *results, strict=True):
        print(f'\n| {title} | Shared queues | Own queues |\n| --- | --- | --- |')
        for (name, s), (_, o) in zip(shared, owned, strict=True):
            print(f'| {name} | {s} | {o} |')
    if exceptions:
        print('\nUnresolved single-arrival CPU exceptions (owner review required; not fleet-wide passes):')
        for candidate, arch, scene, model in sorted(exceptions):
            print(f'- {candidate}, {arch}, {scene}: {model}')
    dispositions = [combine(value for _, value in conditions + screens) for conditions, screens in results]
    return 0 if PASS in dispositions and not exceptions else 1 if dispositions[0] == MISS else 2


if __name__ == '__main__':
    raise SystemExit(main())
