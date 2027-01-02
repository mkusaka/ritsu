#!/usr/bin/env python3
"""Controls for the optional cost screen; pass Rust target triples on the command line."""
from pathlib import Path
import platform
import subprocess
import sys
from tempfile import TemporaryDirectory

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
        lines = [line for line in result.stdout.splitlines() if line.startswith(f'{status} {symbol}')
                 and (rule is None or f'] {rule}' in line)]
        assert len(lines) == count, (status, symbol, rule, lines)

    for rule in ('alloc', 'panic', 'lock', 'outline', 'rmw<=0'):
        expect('PASS', '^cost_plain$', rule)
    for symbol, rule in (('^cost_alloc$', 'alloc'), ('^cost_transitive$', 'alloc'),
                         ('^cost_transitive$', 'panic'), ('::cost_inline_panic$', 'panic'),
                         ('^cost_lock$', 'lock'), ('^cost_rmw$', 'rmw<=0')):
        expect('FAIL', symbol, rule)
    expect('FAIL' if target == 'aarch64-unknown-linux-musl' else 'PASS', '^cost_rmw$', 'outline')
    expect('UNKNOWN', '^cost_indirect$', 'alloc')
    expect('UNKNOWN', '^cost_indirect$', 'stack<=512')
    expect('UNKNOWN', '^cost_plain$', 'stack<=512')
    expect('PASS', '::cost_generic', 'rmw<=0', count=2)
    expect('UNKNOWN', '::cost_never')
    expect('UNKNOWN', '^nonexistent$')
    assert not any(line.startswith('FAIL ::cost_inline_clean') for line in result.stdout.splitlines())
    other = directory / ('stripped-' + target)
    if 'apple' in target:
        other.write_bytes(image.read_bytes())  # DWARF lives in the dSYM, which was not copied.
        reason = 'missing Mach-O DWARF'
    else:
        subprocess.run(['llvm-objcopy', '--strip-all', image, other], check=True)
        reason = 'missing .symtab or DWARF'
    result = cli('artifact', other, policy)
    assert result.returncode == 2 and reason in result.stderr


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
    for status, name, rule in (('FAIL', 'fixed', 'stack<=256'), ('PASS', 'fixed', 'stack<=1024'),
                               ('UNKNOWN', 'dynamic', 'stack<=1024')):
        assert any(line.startswith(f'{status} ^{name}$') and f'] {rule}' in line
                   for line in result.stdout.splitlines())


def main():
    targets = sys.argv[1:]
    if not targets:
        arch = {'arm64': 'aarch64'}.get(platform.machine(), platform.machine())
        targets = [f'{arch}-apple-darwin' if sys.platform == 'darwin' else f'{arch}-unknown-linux-musl']
    result = cli('source', CASES)
    assert result.returncode == 0
    expected = {f'{n}: REVIEW {kind}:' for n, line in enumerate(CASES.read_text().splitlines(), 1)
                for kind in ('heap', 'dyn', 'unsafe') if f'// {kind} yes' in line}
    actual = {line.removeprefix(f'{CASES}:').rsplit(': ', 1)[0] + ':'
              for line in result.stdout.splitlines()}
    assert actual == expected, result.stdout
    with TemporaryDirectory() as work:
        directory = Path(work)
        policy = directory / 'cost.policy'
        policy.write_text(POLICY)
        for target in targets:
            fixture(directory, target, policy)
            if 'linux' in target:
                stack(directory, target)
    print('cost controls passed')


if __name__ == '__main__':
    main()
