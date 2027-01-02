#!/usr/bin/env python3
"""Controls for the optional cost screen; pass Rust target triples on the command line."""
from graphlib import CycleError
from hashlib import file_digest
from pathlib import Path
import platform
import re
import subprocess
import sys
from tempfile import TemporaryDirectory

from checkers.cost_paths import loop_free, project_inline

ROOT = Path(__file__).resolve().parent
TOOL = ROOT / 'costlint.py'
CASES = ROOT / 'checkers/cost_cases.rs'
POLICY = r'''
^cost_plain$; alloc; panic; lock; outline; rmw<=0; stack<=512
^cost_alloc$; alloc
^cost_transitive$; alloc; panic
::cost_inline_panic$; panic
::cost_inline_clean$; panic; alloc
^cost_lock$; lock
^cost_rmw$; outline; rmw<=0
^cost_indirect$; alloc; stack<=512
::cost_generic(?:::<|$); rmw<=0
::cost_never(?:::<|$); alloc
^nonexistent$; panic
'''
PATH_POLICY = '''
deny normal ^cost_branch$; rmw<=1; rmw<=2
deny normal ^cost_loop$; rmw<=0; rmw<=1
deny normal ^cost_panic_only$; alloc; panic
deny panic ^cost_panic_only$; alloc; panic
deny normal ^cost_unwind_only$; alloc; panic
deny unwind ^cost_unwind_only$; alloc
deny normal ^cost_cold_branch$; alloc
deny cold ^cost_cold_branch$; alloc
deny normal ^cost_indirect$; rmw<=0
warn normal ^not_emitted$; rmw<=0
allow normal ^cost_rmw$; rmw<=0
'''


def cli(*args):
    return subprocess.run([sys.executable, TOOL, *args], text=True, capture_output=True)


def fixture(directory, target, policy):
    image = directory / target
    link = ['-Clinker=rust-lld', '-Clinker-flavor=ld.lld'] if 'musl' in target else ['-Csplit-debuginfo=packed']
    subprocess.run(['rustc', '+stable', '--edition=2024', '-g', '-O', '--target', target,
                    *link, CASES, '-o', image], check=True)
    result = cli('artifact', image, policy)
    print(target, result.returncode, result.stdout, sep='\n')
    assert result.returncode == 2

    def expect(status, symbol, rule=None, count=1):
        lines = [line for line in result.stdout.splitlines() if line.startswith(f'{status} deny all {symbol}')
                 and (rule is None or f'] {rule}:' in line)]
        assert len(lines) == count, (status, symbol, rule, lines)

    for rule in ('alloc', 'panic', 'lock', 'outline', 'rmw<=0'):
        expect('pass', '^cost_plain$', rule)
    for symbol, rule in (('^cost_alloc$', 'alloc'), ('^cost_transitive$', 'alloc'),
                         ('^cost_transitive$', 'panic'), ('::cost_inline_panic$', 'panic'),
                         ('^cost_lock$', 'lock'), ('^cost_rmw$', 'rmw<=0')):
        expect('over', symbol, rule)
    expect('over' if target == 'aarch64-unknown-linux-musl' else 'pass', '^cost_rmw$', 'outline')
    expect('inconclusive', '^cost_indirect$', 'alloc')
    expect('inconclusive', '^cost_indirect$', 'stack<=512')
    expect('inconclusive', '^cost_plain$', 'stack<=512')
    expect('pass', '::cost_generic', 'rmw<=0', count=2)
    expect('not found', '::cost_never')
    expect('not found', '^nonexistent$')
    assert not any(line.startswith('over deny all ::cost_inline_clean') for line in result.stdout.splitlines())
    other = directory / ('stripped-' + target)
    if 'apple' in target:
        other.write_bytes(image.read_bytes())  # DWARF lives in the dSYM, which was not copied.
        reason = 'missing Mach-O DWARF'
    else:
        subprocess.run(['llvm-objcopy', '--strip-all', image, other], check=True)
        reason = 'missing .symtab or DWARF'
    result = cli('artifact', other, policy)
    assert result.returncode == 2 and reason in result.stderr
    return image


def paths(directory, image):
    policy = directory / 'paths.policy'
    policy.write_text(PATH_POLICY)
    result = cli('artifact', image, policy)
    print(result.stdout, end='')
    assert result.returncode == 2, result.stderr
    assert 'not found warn' in result.stdout and 'over allow' not in result.stdout
    for status, scope, name, rule in (
        ('over', 'normal', 'cost_branch', 'rmw<=1'), ('pass', 'normal', 'cost_branch', 'rmw<=2'),
        ('over', 'normal', 'cost_loop', 'rmw<=0'), ('pass', 'normal', 'cost_loop', 'rmw<=1'),
        ('pass', 'normal', 'cost_panic_only', 'alloc'), ('pass', 'normal', 'cost_panic_only', 'panic'),
        ('over', 'panic', 'cost_panic_only', 'alloc'), ('over', 'panic', 'cost_panic_only', 'panic'),
        ('pass', 'normal', 'cost_unwind_only', 'alloc'), ('pass', 'normal', 'cost_unwind_only', 'panic'),
        ('over' if 'linux' in image.name else 'inconclusive', 'unwind', 'cost_unwind_only', 'alloc'),
        ('pass', 'normal', 'cost_cold_branch', 'alloc'), ('over', 'cold', 'cost_cold_branch', 'alloc'),
    ):
        assert any(line.startswith(f'{status} deny {scope} ^{name}$') and f'] {rule}:' in line
                   for line in result.stdout.splitlines()), (status, scope, name, rule)
    row = next(line for line in result.stdout.splitlines() if line.startswith('inconclusive deny normal ^cost_indirect$'))
    root, site, raw = re.search(r'body (0x[0-9a-f]+)\].*: (0x[0-9a-f]+): indirect transfer, bytes ([0-9a-f]+)', row).groups()
    offset = int(site, 16) - int(root, 16)
    with image.open('rb') as executable:
        digest = file_digest(executable, 'sha256').hexdigest()
    build = f'image {digest}\n'
    probe = 'deny normal ^cost_indirect$; rmw<=0\n'
    edge = f'assume cost_indirect +{offset:#x} {raw}; opaque callback excluded\n'
    for text, code, evidence in (
        (probe + build + edge, 0, 'pass under 1 assumptions'),
        (probe + build + edge.replace(raw, '00'), 2, 'stale assumption'),
        (probe + edge, 2, 'assumptions require an image SHA256'),
        (probe + build.replace(digest, '0' * 64) + edge, 2, 'image SHA256 differs'),
        ('deny normal ^cost_plain$; rmw<=0\n' + build + edge, 2, 'unused by any selected path'),
        ('warn normal ^not_emitted$; alloc\nallow normal ^cost_rmw$; rmw<=0\n', 0, 'not found warn'),
    ):
        policy.write_text(text)
        result = cli('artifact', image, policy)
        assert result.returncode == code and evidence in result.stdout + result.stderr, result
        if code == 0 and text.startswith(probe):
            assert 'opaque callback excluded' in result.stdout


def stack(directory, target):
    source = directory / 'stack.c'
    source.write_text('''
int fixed(int x) { volatile unsigned char a[512]; a[x & 511] = 1; return a[x & 511]; }
int dynamic(int n) { volatile unsigned char a[n]; a[0] = 1; return a[n - 1]; }
''')
    image = directory / 'stack'
    subprocess.run(['clang', '--target=' + target, '-O2', '-g', '-fstack-size-section',
                    '-nostdlib', '-static', '-fuse-ld=lld', '-Wl,-e,fixed', source, '-o', image], check=True)
    policy = directory / 'stack.policy'
    policy.write_text('^fixed$; stack<=256; stack<=1024\n^dynamic$; stack<=1024\n')
    result = cli('artifact', image, policy)
    print(result.stdout, end='')
    assert result.returncode == 2
    for status, name, rule in (('over', 'fixed', 'stack<=256'), ('pass', 'fixed', 'stack<=1024'),
                               ('inconclusive', 'dynamic', 'stack<=1024')):
        assert any(line.startswith(f'{status} deny all ^{name}$') and f'] {rule}:' in line
                   for line in result.stdout.splitlines())


def main():
    graph = {None: (0, 1), 0: (2,), 1: (2,), 2: (0, 3), 3: ()}
    try:
        loop_free(graph, set())
    except CycleError:
        pass
    else:
        raise AssertionError('a counted irreducible cycle was silently removed')
    order, pred = loop_free(graph, {0, 2})
    assert len(order) == 4 and pred[3]
    projected, exits = project_inline(graph, {3}, {1, 3})
    assert set(projected[None]) == {1, 3} and projected[1] == (3,) and exits == {3}
    targets = sys.argv[1:]
    if not targets:
        arch = {'arm64': 'aarch64'}.get(platform.machine(), platform.machine())
        targets = [f'{arch}-apple-darwin' if sys.platform == 'darwin' else f'{arch}-unknown-linux-musl']
    with TemporaryDirectory() as work:
        directory = Path(work)
        policy = directory / 'cost.policy'
        policy.write_text(POLICY)
        for target in targets:
            image = fixture(directory, target, policy)
            if 'linux' in target:
                stack(directory, target)
            paths(directory, image)
    print('cost controls passed')


if __name__ == '__main__':
    main()
