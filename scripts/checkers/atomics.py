"""Check the source-site columns of the weak memory review. No Rust build required."""
from pathlib import Path
import re
import sys


DOC = Path('docs/atomic-accesses.md')
ACCESS = re.compile(r'\.(load|store|swap|fetch_\w+|compare_exchange(?:_weak)?|(?:try_)?update)\s*\('
                    r'|\b(fence|compiler_fence)\s*\(')
ORDER = re.compile(r'\b(Relaxed|Release|Acquire|AcqRel|SeqCst|LOAD|SUCCESS|FAILURE)\b')


def sites():
    for crate in ('ritsu', 'ritsu-core-proto'):
        root = Path('crates', crate, 'src')
        for path in sorted(root.rglob('*.rs')):
            if path.name.startswith('kani_'):
                continue  # Sequential harnesses that only Kani compiles.
            text = re.sub(r'//[^\n]*', '', path.read_text())
            if path.name == 'uring_transition.rs':
                names = re.search(r'\$emit!\s*\{\s*(\w+),\s*(\w+),\s*(\w+)\s*\}', text)
                aliases = dict(zip(('LOAD', 'SUCCESS', 'FAILURE'), names.groups(), strict=True))
            else:
                aliases = {}
            for match in ACCESS.finditer(text):
                # Count both accesses in store(load(...)); CAS has two orderings.
                depth = 1
                args = []
                for c in text[match.end():]:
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
                yield f'{crate}/{path.relative_to(root)}:{line}', field + op, order


def check():
    actual = list(sites())
    rows = [line.strip('| ').split(' | ') for line in DOC.read_text().splitlines()
            if line.startswith('| ritsu')]
    if not actual or len(actual) != len(rows):
        sys.exit(f'{len(rows)} review rows for {len(actual)} accesses')
    probes = {}
    for i, (site, row) in enumerate(zip(actual, rows), 1):
        if tuple(row[:3]) != site or len(row) != 5 or not all(row):
            sys.exit(f'Review {DOC} row {i}: expected {site}, found {row}')
        tool = row[3].split('→')[0]
        if not re.search(r'\b(iRC11|Loom|Miri|herd7|GenMC)\b', tool):
            sys.exit(f'No checker for {site}')
        if tool.startswith('GenMC test'):
            kind = re.fullmatch(r'GenMC test (Bool|Usize|U32|U64) \+handoff', tool)
            op = site[1].split('.')[-1]
            if not kind or op not in ('load', 'store', 'swap', 'fetch_add', 'fetch_sub'):
                sys.exit(f'Review test cut for {site}')
            key = kind[1], op, site[2]
            probes[key] = probes.get(key, 0) + 1
    tests = sum(probes.values())
    print(f'{len(actual)} atomic sites = {len(rows)} rows mapped to checkers; '
          f'{len(rows) - tests} runtime, {tests} test in {len(probes)} GenMC cuts')
    return probes


if __name__ == '__main__':
    check()
