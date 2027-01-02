"""Reviewed limits on physical, executed functions in costgate's existing window."""
import csv
from collections import Counter, defaultdict
from difflib import get_close_matches
import json
import re
import shlex

FIELDS = ('operation', 'core', 'function', 'instances', 'cost', 'scope', 'at_most', 'level', 'expected', 'reason', 'caller_ir')
COSTS = ('instructions', 'rmw', 'heap_calls', 'bytes', 'syscalls')
LEVELS = ('allow', 'warn', 'deny')
SHIM = re.compile(r'(?:.*\s)?(?:[^ ]*::)?__(?:rust|rdl)_(?:alloc(?:_zeroed)?|realloc)$')


def policy_key(row):
    return tuple(row[key] for key in FIELDS[:6])


def rows(lines, operations, cores):
    reader = csv.DictReader(lines)
    if tuple(reader.fieldnames or ()) != FIELDS:
        raise ValueError('invalid function budget header')
    seen = set()
    for row in reader:
        if (set(row) != set(FIELDS) or not all(row.values()) or policy_key(row) in seen
                or row['operation'] not in operations or row['core'] not in cores
                or row['instances'] not in ('exact', 'each', 'sum') or row['cost'] not in COSTS
                or row['scope'] not in ('self', 'inclusive') or row['level'] not in LEVELS
                or not re.fullmatch(r'[0-9]+', row['at_most']) or not row['reason'].strip()
                or any('\n' in value or '\r' in value for value in row.values())):
            raise ValueError(f'invalid function budget: {row}')
        expected = roster(row)
        if row['instances'] != 'exact':
            try:
                re.compile(row['function'])
            except re.error as error:
                raise ValueError(f'invalid function pattern: {row["function"]}') from error
        if (row['instances'] == 'exact' and expected != {row['function']: 1}
                or any(not matches(row, name) or n < 1 for name, n in expected.items())):
            raise ValueError(f'invalid expected instances: {row}')
        callers = json.loads(row['caller_ir'])
        if (not isinstance(callers, dict) or callers.keys() - {'x86_64', 'aarch64'}
                or any(not isinstance(c, dict) or any(type(v) is not int or v < 0 for v in c.values())
                       for c in callers.values())):
            raise ValueError(f'invalid function caller baseline: {row}')
        seen.add(policy_key(row))
        yield row
    if len(seen) > 30:
        raise ValueError('review at most 30 function budgets')


def roster(row):
    # Use counts too: stripping a Rust hash is not a license to merge two bodies.
    expected = Counter(row['expected'].split('\t'))
    return expected


def matches(row, name):
    return (name == row['function'] if row['instances'] == 'exact'
            else re.fullmatch(row['function'], name) is not None)


def write(file, items):
    writer = csv.DictWriter(file, FIELDS, lineterminator='\n')
    writer.writeheader()
    writer.writerows(items)


def window(counts, own, rmw, edges, name, stacks):
    """Keep linked instances distinct; DSOs have Callgrind names, not ELF identities."""
    ids = {key: i for i, key in enumerate(dict.fromkeys([*own, *(k for edge in edges for k in edge)]))}
    incoming = [[ids[a], ids[b], n, ir] for (a, b), (n, ir) in edges.items()]
    return dict(counts=counts, nodes=[[name(k), own[k], rmw[k], isinstance(k, int)] for k in ids],
                edges=incoming, stacks=[[list(stack), n] for stack, n in stacks.items()])


def legacy_window(totals, profiles):
    """Historical ledgers have only self counts and cannot qualify a deny row."""
    if not profiles.get('instructions'):
        return []
    return [dict(counts=totals, nodes=[[name, ir, profiles.get('rmw', {}).get(name, 0), not name.startswith('[')]
                                     for name, ir in profiles['instructions'].items()], edges=[], stacks=[], legacy=True)]


class Window:
    def __init__(self, data):
        self.nodes, self.counts, self.stacks = data['nodes'], data['counts'], data['stacks']
        self.legacy = data.get('legacy', False)
        self.out, self.parents = defaultdict(dict), defaultdict(dict)
        self.heap = Counter()
        self.total_heap = self.counts['allocations'] + self.counts['reallocations']
        for a, b, n, ir in data['edges']:
            self.out[a][b] = self.parents[b][a] = ir
            # Count entrance to the Rust allocator shim once, never its libc calls or shim-to-shim calls.
            if SHIM.fullmatch(self.nodes[b][0]) and not SHIM.fullmatch(self.nodes[a][0]):
                self.heap[a] += n

    def reachable(self, roots):
        seen, todo = set(), list(roots)
        while todo:
            node = todo.pop()
            if node not in seen:
                seen.add(node)
                todo.extend(self.out[node])
        return seen

    def bounds(self, roots, unit, scope):
        if not roots:
            return 0, 0
        if self.legacy and (scope == 'inclusive' or unit not in ('rmw', 'instructions')):
            total = self.total_heap if unit == 'heap_calls' else self.counts[unit]
            return (0, 0) if total == 0 else None
        if scope == 'inclusive' and any(self.reachable(self.out[r]) & roots for r in roots):
            # Inclusive sum over nested instances or recursive entrances would count a subtree twice.
            return None
        if unit == 'instructions':
            # Like cost-map's Ir, this includes shared-library instructions in callee arcs.
            n = sum(self.nodes[r][1] + (sum(self.out[r].values()) if scope == 'inclusive' else 0) for r in roots)
            return n, n
        if unit == 'syscalls':
            names = {self.nodes[r][0] for r in roots}
            if any(i not in roots and name in names for i, (name, _, _, linked) in enumerate(self.nodes) if linked):
                return 0, self.counts[unit]  # strace stack names cannot separate these addresses
            low = high = observed = 0
            for stack, n in self.stacks:
                observed += n
                frames = stack[:1] if scope == 'self' else stack
                hit = bool(names.intersection(frames))
                low += n * hit
                high += n * (hit or not frames or None in frames or (scope == 'inclusive' and not any(frames)))
            if observed > self.counts[unit]:
                return None
            return low, high + self.counts[unit] - observed
        certain = set(roots)
        reachable = self.reachable(roots) if scope == 'inclusive' else roots
        pending = reachable - certain
        while pending:
            owned = {n for n in pending if self.parents[n] and self.parents[n].keys() <= certain
                     and sum(self.parents[n].values()) == self.nodes[n][1] + sum(self.out[n].values())}
            if not owned:
                break
            certain.update(owned)
            pending.difference_update(owned)
        unresolved = any(self.nodes[i][0].startswith('[cost-work] ') for i in reachable)
        if unit == 'rmw':
            low, high = (sum(self.nodes[i][2] for i in group) for group in (certain, reachable))
            return low, self.counts['rmw'] if unresolved else high
        if self.total_heap == 0:
            return 0, 0
        if self.heap.total() != self.total_heap:
            return 0, self.counts['bytes'] if unit == 'bytes' else self.total_heap
        low, high = (sum(self.heap[i] for i in group) for group in (certain, reachable))
        if unresolved:
            high = self.total_heap
        if unit == 'bytes':
            return (self.counts[unit] if low == self.total_heap else 0,
                    self.counts[unit] if high else 0)
        return low, high

    def callers(self, roots):
        callers = Counter()
        for i in roots:
            for parent, ir in self.parents[i].items():
                callers[self.nodes[parent][0]] += ir
        return callers


def instance_ids(window, row):
    found = defaultdict(list)
    for i, (name, ir, _, linked) in enumerate(window.nodes):
        if ir > 0 and linked and matches(row, name):
            found[name].append(i)
    return found


def measure(row, captures, n):
    if not captures:
        return [('inconclusive', 'need a function-window receipt', None, Counter())]
    windows = [Window(data) for data in captures]
    found = [instance_ids(w, row) for w in windows]
    expected = roster(row)
    actual = [Counter({name: len(ids) for name, ids in run.items()}) for run in found]
    extra = actual[0] - expected | actual[-1] - expected
    missing = expected - actual[-1]
    if extra or missing:
        return [('not found' if missing else 'inconclusive',
                 f'instance set changed; missing {dict(missing)}, new {dict(extra)}', None, Counter())]
    if (row['instances'] == 'each' or len(windows) > 1) and any(count > 1 for count in expected.values()):
        return [('inconclusive', 'cannot pair same-name linked instances', None, Counter())]
    results = []
    groups = ([{name} for name in sorted(expected)] if row['instances'] == 'each' else [set(expected)])
    for names in groups:
        roots = [{i for name in names for i in run.get(name, ())} for run in found]
        limits = [w.bounds(ids, row['cost'], row['scope']) for w, ids in zip(windows, roots)]
        callers = windows[-1].callers(roots[-1])
        if len(windows) == 2:
            callers -= windows[0].callers(roots[0])
        label = ', '.join(sorted(names))
        if any(x is None for x in limits):
            results.append(('inconclusive', f'{label}: overlapping inclusive call paths or incomplete counts', None, callers))
            continue
        lo, hi = limits[-1]
        if len(limits) == 2:
            lo, hi = lo - limits[0][1], hi - limits[0][0]
        ceiling = int(row['at_most']) * n
        status = 'over' if lo > ceiling else 'pass' if 0 <= lo <= hi <= ceiling else 'inconclusive'
        value = str(lo) if lo == hi else f'{lo}..{hi}'
        results.append((status, f'{label}: {value} <= {ceiling} (per {n})', (lo, hi), callers))
    return results


def propose(receipt_rounds, n, *, operation=None, core=None, function=None, instances='exact',
            cost=None, scope=None, limit=5):
    """Rank large resource consumers; proposal ceilings are observations, not promises."""
    common = set.intersection(*(set(round_) for round_ in receipt_rounds))
    for cell in sorted(common):
        op, owner = cell.split('/')
        if (operation and op != operation) or (core and owner != core):
            continue
        cases = [round_[cell][1]['function_windows'] for round_ in receipt_rounds]
        names = set.intersection(*({name for name, ir, _, linked in windows[-1]['nodes'] if ir and linked}
                                   for windows in cases))
        for unit in ((cost,) if cost else ('rmw', 'heap_calls', 'syscalls')):
            ranked = []
            unit_scope = scope or ('inclusive' if unit == 'syscalls' else 'self')
            for name in ([function] if function else sorted(names)):
                if not function and not name.lstrip('<').startswith(('ritsu::', 'ritsu_')):
                    continue
                row = dict(zip(FIELDS, (op, owner, name, instances, unit, unit_scope, '0', 'warn', name, 'REVIEW', '{}'), strict=True))
                ids = instance_ids(Window(cases[0][-1]), row)
                if not ids or instances == 'exact' and len(ids[name]) != 1:
                    continue
                row['expected'] = '\t'.join(nm for nm in sorted(ids) for _ in ids[nm])
                values = [report[2] for windows in cases for report in measure(row, windows, n)]
                if all(v is not None and v[0] == v[1] and v[0] >= 0 for v in values):
                    value = max(v[0] for v in values)
                    if value or function:
                        ranked.append((value, row | {'at_most': str((value + n - 1) // n)}))
            yield from (r for _, r in sorted(ranked, key=lambda x: (-x[0], x[1]['function']))[:limit])


def check(items, measured, n, compiler, *, arch=None, baseline=None, base=None, quiet=False):
    failed = False
    for row in items:
        cell = f"{row['operation']}/{row['core']}"
        profiles = measured.get(cell, ({}, {}))[1]
        captures = profiles.get('function_windows')
        old = (baseline or {}).get(cell, ({}, {}))[1].get('function_windows')
        before = measure(row, old, n) if old else []
        for i, (status, detail, _, callers) in enumerate(measure(row, captures, n)):
            level = row['level']
            if status == 'pass' and quiet:
                continue
            print(f"function {status} [{level}] {cell}/{row['cost']}/{row['scope']}: {detail}; {row['reason']}")
            if status == 'pass':
                continue
            failed |= level == 'deny'
            recorded = json.loads(row['caller_ir']).get(arch)
            prior = before[i][3] if i < len(before) else Counter(recorded or {})
            growth = callers - prior if i < len(before) or recorded else Counter()
            hint = growth.most_common(1) or callers.most_common(1)
            if hint:
                print(f"  {'caller arc Ir grew' if growth else 'observed caller (no paired arc growth evidence)'}: {hint[0][0]} ({hint[0][1]})")
            selectors = list(roster(row))
            if status == 'not found':
                names = {name for name, ir, _, linked in captures[-1]['nodes'] if linked and ir}
                candidates = get_close_matches(selectors[0], sorted(names), n=3, cutoff=.68)
                if candidates:
                    print('  possible replacement/caller (not proof of a rename or inline): ' + ', '.join(candidates))
                if old:
                    former = Window(old[-1])
                    prior = former.callers({i for ids in instance_ids(former, row).values() for i in ids})
                if prior:
                    print('  former callers: ' + ', '.join(k for k, _ in prior.most_common(3)))
            cmd = ['python3', 'scripts/ir-debug.py', '--costgate', '--toolchain', compiler]
            if base:
                cmd += ['--against', base]
            print('  inspect: ' + shlex.join([*cmd, '--', *selectors, *([hint[0][0]] if hint else [])]))
    return failed
