"""Check two narrow async correctness conventions in Rust source."""
import argparse
from pathlib import Path
import re

from rust_source import Source

# Only direct synchronous acquisitions and direct calls, not inferred Rust types.
EVENT = re.compile(
    r"\blet\s+(?:mut\s+)?(?P<guard>\w+)\s*=\s*[^;{}]*?\.\s*lock\s*\(\s*\)\s*\.\s*"
    r"(?:unwrap\s*\(\s*\)|expect\s*\(\s*\))\s*(?=;)"
    r"|(?<![\w.:])(?:(?:std|core)::mem::)?drop\s*\(\s*(?P<release>\w+)\s*\)"
    r"|(?P<run>(?:(?P<receiver>\b\w+)|\.\s*waker\s*\(\s*\))\s*"
    r"\.\s*(?P<method>clone|clone_from|wake|wake_by_ref)\s*\()"
    r"|(?P<block>[{}])"
)
INTERRUPTED = re.compile(
    r"\bErrorKind\s*::\s*Interrupted\s*=>\s*(?:\{\s*)?(?:return\s+)?"
    r"(?:(?:Poll\s*::\s*)?Ready\s*\(\s*)?Ok\s*\("
)


def callbacks(source):
    for _, start, begin, end, in_macro in source.functions:
        if in_macro or source.tested(begin):
            continue
        code = source.code[begin:end]
        if not re.search(r"\.\s*lock\b", code):
            continue
        # A private clone may take an internal scheduler waker; its callers are not resolved here.
        visible = re.search(r"\bpub(?:\([^)]*\))?\s+(?:(?:async|unsafe)\s+)*$", source.code[:start])
        wakers = set(re.findall(r"\b(\w+)\s*:\s*&?\s*(?:\w+::)*Waker\b", source.code[start:begin]))
        wakers.update(re.findall(r"\blet\s+(\w+)\s*=\s*\w+\.waker\s*\(", code))
        scopes = []
        for hit in EVENT.finditer(code):
            if hit['block'] == '{':
                scopes.append(({}, set()))
            elif hit['block'] == '}':
                scopes.pop()
            elif hit['guard']:
                scopes[-1][0][hit.start()] = hit['guard']
            elif hit['release'] and code[:hit.start()].rstrip().endswith(('{', '}', ';')):
                for bindings, _ in reversed(scopes):
                    matches = [site for site, name in bindings.items() if name == hit['release']]
                    if matches:
                        scopes[-1][1].add(matches[-1])
                        break
            elif hit['run'] and (hit['method'].startswith('wake') or
                                 (visible and (hit['receiver'] in wakers or hit['receiver'] is None))):
                released = set().union(*(done for _, done in scopes))
                if live := [name for held, _ in scopes for site, name in held.items() if site not in released]:
                    yield begin + hit.start(), 'guarded-waker', (
                        f"Waker code can re-enter with `{live[-1]}` held; move the call after unlocking"
                    )


def diagnostics(path):
    text = path.read_text()
    if 'Interrupted' not in text and not ('lock' in text and ('wake' in text or 'Waker' in text)):
        return
    source = Source(path)
    hits = list(callbacks(source))
    hits.extend((hit.start(), 'interrupted-success', 'Interrupted is not progress; retry within the same budget or propagate the error')
                for hit in INTERRUPTED.finditer(source.code) if not source.tested(hit.start()))
    for offset, rule, message in sorted(hits):
        yield source.code.count('\n', 0, offset) + 1, rule, message


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('paths', nargs='*', type=Path, help='Rust files (default: crates/*/src)')
    args = parser.parse_args()
    failed = False
    paths = args.paths or sorted(Path('crates').glob('*/src/**/*.rs'))
    if not paths:
        parser.error('run from the repository root or provide Rust paths')
    for path in paths:
        for line, rule, message in diagnostics(path):
            print(f'{path}:{line}: {rule}: {message}')
            failed = True
    return int(failed)


if __name__ == '__main__':
    raise SystemExit(main())
