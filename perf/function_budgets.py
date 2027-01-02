"""Advisory ceilings on costgate's existing, executed windows."""
import csv
from collections import Counter, defaultdict
from difflib import get_close_matches
import json
import re
import shlex

FIELDS = ('operation', 'core', 'function', 'instances', 'cost', 'scope', 'at_most', 'level', 'expected', 'reason', 'caller_ir')
SCOPES = dict(instructions='self', rmw='self', heap_calls='self', syscalls='window')
LEVELS = ('allow', 'warn', 'deny')
SHIM = re.compile(r'(?:__rustc::)?__(?:rust|rdl)_(?:alloc(?:_zeroed)?|realloc)')


def policy_key(row):
    return tuple(row[key] for key in FIELDS[:6])


def roster(row):
    return Counter(row['expected'].split('\t'))


def rows(lines, operations, cores):
    reader = csv.DictReader(lines)
    if tuple(reader.fieldnames or ()) != FIELDS:
        raise ValueError('invalid function budget header')
    seen = set()
    for row in reader:
        if (set(row) != set(FIELDS) or not all(row.values()) or policy_key(row) in seen
                or row['operation'] not in operations or row['core'] not in cores
                or row['instances'] not in ('exact', 'each', 'sum') or SCOPES.get(row['cost']) != row['scope']
                or row['level'] not in LEVELS or not re.fullmatch(r'[0-9]+', row['at_most'])
                or not row['reason'].strip() or any('\n' in v or '\r' in v for v in row.values())):
            raise ValueError(f'invalid function budget: {row}')
        if row['instances'] == 'exact':
            if roster(row) != {row['function']: 1}:
                raise ValueError(f'invalid expected instance: {row}')
        else:
            try:
                pattern = re.compile(row['function'])
            except re.error as error:
                raise ValueError(f'invalid function pattern: {row["function"]}') from error
            if row['scope'] == 'window' or not all(pattern.fullmatch(name) for name in roster(row)):
                raise ValueError(f'invalid expected instances: {row}')
        callers = json.loads(row['caller_ir'])
        if not isinstance(callers, dict) or any(not isinstance(c, dict) or any(type(v) is not int or v < 0 for v in c.values())
                                                for c in callers.values()):
            raise ValueError(f'invalid caller reference: {row}')
        seen.add(policy_key(row))
        yield row
    if len(seen) > 30:
        raise ValueError('review at most 30 function budgets')


def write(file, items):
    writer = csv.DictWriter(file, FIELDS, lineterminator='\n')
    writer.writeheader()
    writer.writerows(items)


def window(counts, own, rmw, sites, name):
    hits, arcs = sites
    targets, callers = defaultdict(set), defaultdict(Counter)
    for (parent, pc, callee), ir in arcs.items():
        if (parent, pc) in hits:
            targets[parent, pc].add(callee)
            callers[callee][name(parent)] += ir
    heap = Counter()
    for (parent, pc), callees in targets.items():
        # calls= can include uncollected entries. Use collected Ir at the actual call instruction.
        if not SHIM.fullmatch(name(parent)) and all(isinstance(c, int) and SHIM.fullmatch(name(c)) for c in callees):
            heap[parent] += hits[parent, pc]
    exact_heap = heap.total() == counts['allocations'] + counts['reallocations']
    return dict(syscalls=counts['syscalls'], symbols=[
        [name(i), ir, rmw[i], heap[i] if exact_heap else None, callers[i]]
        for i, ir in own.items() if isinstance(i, int) and ir > 0])


def selected(row, window):
    if 'symbols' not in window:
        raise ValueError('need a self-count function receipt; recapture with --function-windows')
    matches = re.compile(row['function']).fullmatch if row['instances'] != 'exact' else lambda n: n == row['function']
    return [body for body in window['symbols'] if matches(body[0])]


def measure(row, windows, n):
    if not windows:
        return [('inconclusive', 'need a function-window receipt', None, Counter())]
    bodies = [selected(row, w) for w in windows]
    expected = roster(row)
    actual = [Counter(b[0] for b in part) for part in bodies]
    missing, extra = expected - actual[-1], (actual[0] - expected) | (actual[-1] - expected)
    if missing or extra:
        return [('not found' if missing else 'inconclusive',
                 f'instance set changed; missing {dict(missing)}, new {dict(extra)}', None, Counter())]
    if (row['instances'] == 'each' or len(windows) > 1) and max(expected.values()) > 1:
        return [('inconclusive', 'cannot pair same-name linked instances', None, Counter())]
    groups = [{k} for k in sorted(expected)] if row['instances'] == 'each' else [set(expected)]
    results = []
    unit = row['cost']
    for names in groups:
        values, parents = [], []
        for part, receipt in zip(bodies, windows, strict=True):
            matching = [b for b in part if b[0] in names]
            callers = Counter()
            for b in matching:
                callers.update(b[4])
            parents.append(callers)
            if unit == 'syscalls':
                values.append(receipt['syscalls'])
            else:
                counts = [b[('instructions', 'rmw', 'heap_calls').index(unit) + 1] for b in matching]
                values.append(None if None in counts else sum(counts))
        value = None if None in values else values[-1] - (values[0] if len(values) == 2 else 0)
        callers = parents[-1] - parents[0] if len(parents) == 2 else parents[0]
        limit = int(row['at_most']) * n
        status = 'inconclusive' if value is None or value < 0 else 'over' if value > limit else 'pass'
        detail = 'allocator sites did not reconcile with native census' if value is None else f'{value} (limit {limit} per {n})'
        results.append((status, ', '.join(sorted(names)) + ': ' + detail, value, callers))
    return results


def propose(rounds, n, *, operation=None, core=None, function=None, instances='exact', cost=None, limit=3):
    for cell in sorted(set.intersection(*(set(r) for r in rounds))):
        op, owner = cell.split('/')
        if operation and op != operation or core and owner != core:
            continue
        cases = [r[cell][1].get('function_windows') for r in rounds]
        if not all(cases):
            continue
        names = {b[0] for b in cases[0][-1]['symbols'] if b[0].lstrip('<').startswith(('ritsu::', 'ritsu_'))}
        for unit in ((cost,) if cost else ('rmw', 'heap_calls')):
            ranked = []
            for name in ([function] if function else sorted(names)):
                row = dict(zip(FIELDS, (op, owner, name, instances, unit, SCOPES[unit], '0', 'warn', name, 'REVIEW', '{}'), strict=True))
                actual = Counter(b[0] for b in selected(row, cases[0][-1]))
                if not actual or instances == 'exact' and actual != {name: 1}:
                    continue
                row['expected'] = '\t'.join(sorted(actual.elements()))
                values = [result[2] for part in cases for result in measure(row, part, n)]
                if all(v is not None and v >= 0 for v in values) and (function or max(values)):
                    value = max(values)
                    ranked.append((value, row | {'at_most': str((value + n - 1) // n)}))
            yield from (r for _, r in sorted(ranked, key=lambda x: (-x[0], x[1]['function']))[:limit])


def check(items, measured, n, compiler, *, arch=None, base=None, quiet=False, strict=False):
    failed = False
    for row in items:
        cell = f"{row['operation']}/{row['core']}"
        windows = measured.get(cell, ({}, {}))[1].get('function_windows')
        for status, detail, _, callers in measure(row, windows, n):
            level = row['level']
            if status == 'pass' and quiet:
                continue
            print(f"function {status} [{level}] {cell}/{row['cost']}/{row['scope']}: {detail}; {row['reason']}")
            if status == 'pass':
                continue
            failed |= strict or level == 'deny'
            prior = Counter(json.loads(row['caller_ir']).get(arch, {}))
            growth = callers - prior if prior else Counter()
            hint = growth.most_common(1) or callers.most_common(1)
            if hint:
                print(f"  {'caller arc Ir grew' if growth else 'observed caller (no growth established)'}: {hint[0][0]} ({hint[0][1]})")
            selectors = list(roster(row))
            if status == 'not found':
                names = {b[0] for b in windows[-1]['symbols']}
                candidates = get_close_matches(selectors[0], sorted(names), n=3, cutoff=.68)
                if candidates:
                    print('  possible replacement (not proof of a rename): ' + ', '.join(candidates))
                if prior:
                    print('  former callers: ' + ', '.join(k for k, _ in prior.most_common(3)))
            cmd = ['python3', 'scripts/ir-debug.py', '--costgate', '--toolchain', compiler]
            if base:
                cmd += ['--against', base]
            print('  inspect: ' + shlex.join([*cmd, '--', *selectors, *([hint[0][0]] if hint else [])]))
    return failed
