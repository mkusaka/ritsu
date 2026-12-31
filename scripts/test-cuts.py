"""Ask for a reason when a commit removes tests or assertions or touches a fuzz model.

Checks each commit since origin/main, or since the given base, so that a test which is new
in the range cannot be weakened unseen. State the reason in the message of the commit:

    Tests: the idle connection waits for a timer, since a self-wake now means interrupted

A later commit can add it for an earlier one with "Tests 4c4b9cca: reason".

It counts the assertions of each file, so it does not see an expected value that became
weaker, nor a changed helper or input of a test. Those remain for the reviewer.
"""
from collections import Counter
from pathlib import Path
import re
import subprocess
import sys

TEST = re.compile(r'(?m)^\s*#\[test\]\s+(?:#\[[^\n]*\]\s+)*fn (\w+)')
# A statement up to its semicolon. The text only tells whether an assertion has moved.
ASSERT = re.compile(r'\b(?:prop_|debug_)?assert(?:_eq|_ne)?!\s*\([^;]*;')
SHARED = re.compile(r'#\[path = "\.\./\.\./([^"]+/tests/[^"]+)"\]')


def cuts(files, models):
    """What the change of (path, old text, new text) takes from the tests."""
    tests, asserts, touched = Counter(), {}, []
    for path, old, new in files:
        tests.update(TEST.findall(old))
        tests.subtract(TEST.findall(new))
        if '/tests/' in path or path.startswith('fuzz/') or '#[test]' in old:
            asserts[path] = [Counter(re.sub(r'\s|,(?=\s*\))', '', found) for found in ASSERT.findall(text))
                             for text in (old, new)]
        code = [[line.strip() for line in text.splitlines()
                 if line.strip() and not line.strip().startswith('//')] for text in (old, new)]
        if old and (path in models or path.startswith('fuzz/fuzz_targets/')) and code[0] != code[1]:
            touched.append(path)
    added = sum((new - old for old, new in asserts.values()), Counter())
    # Without those that another file has gained.
    lost = {path: old.total() - new.total() - ((old - new) & (added - (new - old))).total()
            for path, (old, new) in asserts.items()}
    return ([f'test {name}' for name, count in tests.items() if count > 0]
            + [f'{count} fewer assertions in {path}' for path, count in lost.items() if count > 0]
            + [f'fuzz model {path}' for path in touched])


def explained(commit, own, later):
    named = re.findall(r'(?m)^Tests ([0-9a-f]{7,40}): *\S', later)
    return bool(re.search(r'(?m)^Tests: *\S', own)) or any(commit.startswith(n) for n in named)


def git(*args):
    return subprocess.run(['git', *args], check=True, capture_output=True, text=True, errors='replace').stdout


def main(base):
    models = {path for target in Path('fuzz/fuzz_targets').glob('*.rs')
              for path in SHARED.findall(target.read_text())}
    later, result = '', 0
    for commit in git('rev-list', '--no-merges', f'{base}..HEAD').split():
        own = git('log', '-1', '--format=%B', commit)
        files = []
        for line in git('diff-tree', '-r', '-M', '--root', '--no-commit-id', '--name-status', commit,
                        '--', '*.rs').splitlines():
            kind, *paths = line.split('\t')
            files.append((paths[0], '' if kind == 'A' else git('show', f'{commit}^:{paths[0]}'),
                          '' if kind == 'D' else git('show', f'{commit}:{paths[-1]}')))
        found = cuts(files, models)
        if found and not explained(commit, own, later):
            print(f'{commit[:8]} {own.splitlines()[0]}', *found, sep='\n  ')
            result = 1
        later += own
    if result:
        print('Say why in the commit message with a line "Tests: reason". See scripts/test-cuts.py.')
    return result


if __name__ == '__main__':
    sys.exit(main(sys.argv[1] if sys.argv[1:] and sys.argv[1] else 'origin/main'))
