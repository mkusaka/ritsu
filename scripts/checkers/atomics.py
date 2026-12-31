"""Check the source-site columns of the weak memory review. No Rust build required."""
from collections import defaultdict
from pathlib import Path
import re
import sys

sys.path.insert(0, str(Path(__file__).parents[1]))
from rust_source import Source  # noqa: E402

DOC = Path('docs/atomic-accesses.md')
ACCESS = re.compile(r'\.(load|store|swap|fetch_\w+|compare_exchange(?:_weak)?|(?:try_)?update)\s*\('
                    r'|\b(fence|compiler_fence)\s*\(')
ORDER = re.compile(r'\b(Relaxed|Release|Acquire|AcqRel|SeqCst|LOAD|SUCCESS|FAILURE)\b')


def sites():
    """File and function, text and order of each access, and its line for messages."""
    for crate in ('ritsu', 'ritsu-core-proto'):
        root = Path('crates', crate, 'src')
        for path in sorted(root.rglob('*.rs')):
            if path.name.startswith('kani_'):
                continue  # Sequential harnesses that only Kani compiles.
            source = Source(path)
            text = source.code  # Without comments and literals.
            scopes = [(start, end, name) for name, start, _, end, _ in source.functions]
            scopes += [(e[1], e[2], e[3] + '!') for e in source.events if e[0] == 'define']
            if path.name == 'uring_transition.rs':
                names = re.search(r'\$emit!\s*\{\s*(\w+),\s*(\w+),\s*(\w+)\s*\}', text)
                aliases = dict(zip(('LOAD', 'SUCCESS', 'FAILURE'), names.groups(), strict=True))
            else:
                aliases = {}
            for match in ACCESS.finditer(text):
                # Count both accesses in store(load(...)); CAS has two orderings.
                depth = 1
                args = []
                for end, c in enumerate(text[match.end():], match.end()):
                    depth += (c == '(') - (c == ')')
                    if not depth:
                        break
                    if depth == 1:
                        args.append(c)
                else:
                    raise ValueError(f'Unclosed access in {path}')
                orders = ORDER.findall(''.join(args))
                op = match[1] or match[2]
                if not orders:
                    # Vec swaps, spec updates, zero-arg Word::load, macro forwarding.
                    operands = ''.join(args).strip()
                    if op not in ('swap', 'update') and operands and '$order' not in operands:
                        raise ValueError((path, op, operands))
                    continue
                order = '/'.join(aliases.get(o, o) for o in orders)
                line = text.count('\n', 0, match.start()) + 1
                prefix = text[:match.start()].rstrip()
                target = re.search(r'[\w.]+(?:\[[^\]\n]+\]|\(side\))?$', prefix) if match[1] else None
                field = target[0].strip('.') + '.' if target else ''
                scope = max((s for s in scopes if s[0] <= match.start() < s[1]), default=(0, 0, '(no function)'))[2]
                # As on one line, however rustfmt wraps it.
                call = field + op + re.sub(r'\( | ?,? \)', lambda m: m[0].strip(' ,'), ' '.join(text[match.end() - 1:end + 1].split()))
                yield (f'{crate}/{path.relative_to(root)}', scope, call, order), line


def check():
    actual, reviewed = defaultdict(list), defaultdict(int)
    for site, line in sites():
        actual[site].append(line)
    rows = [[cell.replace('\\|', '|') for cell in re.split(r'(?<!\\)\|', line)[1:-1]]
            for line in DOC.read_text().splitlines() if line.startswith('| ritsu')]
    probes = {}
    for row in rows:
        row = [cell.strip() for cell in row]
        if len(row) != 7 or not all(row) or not re.fullmatch(r'[1-9]\d*', row[4]):
            sys.exit(f'Malformed row in {DOC}: {row}')
        site, count = (row[0], row[1], row[2].strip('`'), row[3]), int(row[4])
        reviewed[site] += count
        tool = row[5].split('→')[0]
        if not re.search(r'\b(iRC11|Loom|Miri|herd7|GenMC)\b', tool):
            sys.exit(f'No checker for {site}')
        if tool.startswith('GenMC test'):
            kind = re.fullmatch(r'GenMC test (Bool|Usize|U32|U64) \+handoff', tool)
            op = ACCESS.search(site[2])[1]
            if not kind or op not in ('load', 'store', 'swap', 'fetch_add', 'fetch_sub'):
                sys.exit(f'Review test cut for {site}')
            key = kind[1], op, site[3]
            probes[key] = probes.get(key, 0) + count
    wrong = [f'{" | ".join(site)}: {len(lines)} in the source at line {", ".join(map(str, lines)) or "-"}, '
             f'{reviewed.get(site, 0)} reviewed'
             for site in sorted(actual.keys() | reviewed.keys())
             if len(lines := actual.get(site, [])) != reviewed.get(site, 0)]
    if wrong or not actual:
        sys.exit('\n'.join([f'Review these accesses in {DOC}:', *wrong]))
    total, tests = sum(reviewed.values()), sum(probes.values())
    print(f'{total} atomic sites in {len(rows)} rows mapped to checkers; '
          f'{total - tests} runtime, {tests} test in {len(probes)} GenMC cuts')
    return probes


if __name__ == '__main__':
    check()
