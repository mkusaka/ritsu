"""Check runtime audit citations and list tests still to carry to the new core."""
from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parents[1]
GAPS = ROOT / 'docs/audit-gaps.txt'
CITATION = re.compile(r'(`\w+`(?:, `\w+`)*) \(([^()\s]+\.rs)\)')
TEST = re.compile(r'(?m)^\s*#\[test\]\s+fn (\w+)\s*\(')


def check(crates, audit, rehearsal=''):
    cited = {(path, name) for names, path in CITATION.findall(audit)
             for name in re.findall(r'`(\w+)`', names)}
    if not cited:
        raise ValueError('No runtime audit tests found')
    proto = crates / 'ritsu-core-proto'
    shared = set()
    native = set()
    for directory in ('tests', 'src', '../ritsu/src/core'):
        for source in (proto / directory).rglob('*.rs'):
            code = source.read_text()
            native.update(TEST.findall(code))
            if source.name == 'lib.rs' and source.parent.name == 'core':
                for path in re.findall(r'#\[path = "(\.\./[^"\n]+\.rs)"\]', code):
                    shared.add((source.parent / path).resolve())
            # Direct include!, #[path] modules and cases! in tests/threads.rs.
            for path in re.findall(r'(?m)^\s*(?:include!\(|#\[path = |\w+ )"(\.\./\.\./ritsu/[^"\n]+\.rs)"', code):
                shared.add((source.parent / path).resolve())

    # Only the reviewed test, not every future citation in the same file.
    retained = set()
    for line in rehearsal.splitlines():
        if not line.startswith('| `ritsu'):
            continue
        row = re.fullmatch(r'\| `([^`]+\.rs)` \| `(\w+)` \| `(-p [^`]+)` \| ([^|]+) \|', line)
        if not row:
            raise ValueError(f'Malformed rehearsal row: {line}')
        path, name, args, reason = row.groups()
        target = '--lib' if '/src/' in path else f'--test {Path(path).stem}'
        pair = path, name
        if (pair not in cited or pair in retained or not reason.strip()
                or not args.startswith(f"-p {path.split('/')[0]} ") or not args.endswith(' ' + target)):
            raise ValueError(f'Invalid rehearsal entry for {path} {name}')
        retained.add(pair)

    gaps = []
    for path, name in sorted(cited):
        source = crates / path
        if not source.is_file() or name not in TEST.findall(source.read_text()):
            raise ValueError(f'security-runtime.md: no #[test] {name} in {path}')
        if name not in native and source.resolve() not in shared and (path, name) not in retained:
            gaps.append(f'{path} {name}\n')
    return len(cited), ''.join(gaps)


if __name__ == '__main__':
    try:
        count, gaps = check(ROOT / 'crates', (ROOT / 'docs/security-runtime.md').read_text(),
                            (ROOT / 'docs/audit-rehearsal.md').read_text())
    except ValueError as error:
        raise SystemExit(str(error))
    if sys.argv[1:] == ['--write']:
        GAPS.write_text(gaps)
    elif GAPS.read_text() != gaps:
        raise SystemExit('Review the list from python3 scripts/audit-tests.py --write')
    print(f'Checked {count} runtime audit tests; {len(gaps.splitlines())} without a counterpart or rehearsal entry')
