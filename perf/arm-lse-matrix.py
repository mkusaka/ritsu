#!/usr/bin/env python3
"""Native ARM64 LSE diagnostic. Record rejected comparisons, not fake pairs."""
import json
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
from time import perf_counter_ns

ROOT = Path(__file__).resolve().parent.parent
RECEIPT = runpy.run_path(str(ROOT / 'perf/lse-receipt.py'))
PROFILES = {
    'debug': [],
    'release': ['-Copt-level=3'],
    'lto': ['-Copt-level=3', '-Clto=fat'],
    'cgu1': ['-Copt-level=3', '-Ccodegen-units=1'],
    'cgu16': ['-Copt-level=3', '-Ccodegen-units=16'],
    'abort': ['-Copt-level=3', '-Cpanic=abort'],
    'static-crt': ['-Copt-level=3', '-Ctarget-feature=+crt-static'],
    'dynamic-crt': ['-Copt-level=3', '-Ctarget-feature=-crt-static'],
    'dynamic-std': ['-Copt-level=3', '-Cprefer-dynamic', '-Ctarget-feature=-crt-static'],
    'lse': ['-Copt-level=3', '-Ctarget-feature=+lse'],
    'no-outline': ['-Copt-level=3', '-Ctarget-feature=-outline-atomics'],
}


def run(*args, **kwargs):
    return subprocess.run(args, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                          check=True, timeout=kwargs.pop('timeout', 60), **kwargs).stdout


def emit(**fields):
    print(json.dumps(fields), flush=True)


def minimal(work, target, controls=False):
    source = work / 'repro.rs'
    docs = (ROOT / 'docs/rust-version.md').read_text()
    program = docs.split('<!-- msrv-atomic-repro -->\n```rust\n', 1)[1].split('\n```', 1)[0]
    needle = 'fn main() {\n'
    assert program.count(needle) == 1
    probe = json.dumps(str(ROOT / 'perf/lse-probe.rs'))
    source.write_text(f'#[path = {probe}] mod lse_probe;\n' + program.replace(needle, needle + '''    if std::env::args().nth(1).as_deref() == Some("--lse-receipt") {
        lse_probe::run();
        return;
    }
'''))
    expected = {('1.100.0', 'default', 'release'): 'on',
                ('1.101.0', 'default', 'release'): 'off',
                ('1.101.0', 'default', 'static-crt'): 'on',
                ('1.101.0', 'mold', 'release'): 'on',
                ('1.101.0', 'default', 'lse'): 'inline-lse'}
    cases = []
    for version in (('1.100.0', '1.101.0') if controls else ('1.100.0', '1.101.0', 'beta', 'nightly')):
        identity = run('rustc', '+' + version, '-Vv')
        sysroot = Path(run('rustc', '+' + version, '--print', 'sysroot').strip())
        library = sysroot / f'lib/rustlib/{target}/lib'
        env = os.environ | {'LD_LIBRARY_PATH': str(library)}
        for linker in ('default', 'bfd', 'lld', 'mold'):
            for profile, opt in PROFILES.items():
                key = version, linker, profile
                if controls and key not in expected:
                    continue
                binary = work / f'{version}-{linker}-{profile}'
                fields = dict(version=version, rustc=identity, target=target, linker=linker, profile=profile)
                cc = 'musl-gcc' if target.endswith('-musl') else 'gcc'
                cmd = ['rustc', '+' + version, '--target', target, '-o', binary]
                if linker != 'default':
                    cmd.extend(['-Clinker=' + cc, '-Clink-arg=-fuse-ld=' + linker])
                    if cc == 'musl-gcc':
                        cmd.append('-Clink-self-contained=no')
                try:
                    run(*cmd, *opt, source)
                except subprocess.CalledProcessError as error:
                    emit(**fields, status='build-failed', error=error.stderr[-2500:])
                    continue
                files = [binary]
                dynamic = run('readelf', '-d', binary)
                files.extend(p for p in library.glob('libstd-*.so') if f'[{p.name}]' in dynamic)
                fields['constructors'] = [f'{p.name}:{line.split()[-1]}' for p in files
                                          for line in run('nm', '--defined-only', p).splitlines()
                                          if 'init_have_lse_atomics' in line or 'RUST_LSE_INIT' in line]
                try:
                    fields['receipt'] = RECEIPT['receipt'](binary, env=env)
                    if controls:
                        fields['expected'] = expected[key]
                        emit(**fields, status='receipt-control')
                except (ValueError, subprocess.SubprocessError) as error:
                    emit(**fields, status='unknown', error=str(error))
                    continue
                cases.append((binary, fields, env))
    for round_ in range(3):
        for binary, fields, env in (cases if round_ % 2 == 0 else reversed(cases)):
            try:
                sample = run(binary, '1000000', env=env).split()
                assert len(sample) == 1 and int(sample[0]) > 0, sample
                emit(**fields, status='ok', round=round_, operations=1000000, ns=int(sample[0]))
            except (AssertionError, ValueError, subprocess.SubprocessError) as error:
                emit(**fields, status='run-failed', error=str(error))
                if controls:
                    raise
    if controls:
        assert len(cases) == len(expected), 'missing receipt controls'
        misses = [f for _, f, _ in cases if f['receipt'] != f['expected']]
        assert not misses, misses


def workloads(work):
    arms = {}
    manifest = ROOT / 'perf/connmem/Cargo.toml'
    for version in ('1.100.0', '1.101.0'):
        for mode in ('portable', 'lse'):
            label = version, mode
            out = work / ('-'.join(label))
            flags = '-Ctarget-feature=+lse' if mode == 'lse' else ''
            run('cargo', '+' + version, 'build', '--locked', '--release', '--manifest-path', manifest,
                '--bin', 'cost-work', '--no-default-features', '--features', 'cost-map', '--target-dir', out,
                env=os.environ | {'RUSTFLAGS': flags}, timeout=900)
            binary = out / 'release/cost-work'
            arms[label] = binary, RECEIPT['receipt'](binary)
            emit(version=version, mode=mode, receipt=arms[label][1])
    for mode in ('portable', 'lse'):
        try:
            RECEIPT['require_match']([arms[version, mode][1] for version in ('1.100.0', '1.101.0')])
            emit(comparison=mode, status='matched')
        except ValueError as error:
            emit(comparison=mode, status='refused', reason=str(error))
    pairs = list(arms.items())
    for round_ in range(3):
        for (version, mode), (binary, state) in (pairs if round_ % 2 == 0 else reversed(pairs)):
            for core in ('ritsu', 'proto-lazy', 'tokio'):
                for op in ('spawn', 'burst', 'wake'):
                    for n in (1000, 2000):
                        started = perf_counter_ns()
                        result = run(binary, core, op, str(n))
                        elapsed = perf_counter_ns() - started
                        assert result.strip() == f'ok,{core},{op},{n}', result
                        emit(version=version, mode=mode, receipt=state, core=core, op=op,
                             round=round_, iterations=n, replies=n * (8 if op == 'burst' else 1), ns=elapsed)


if __name__ == '__main__':
    assert run('uname', '-sm').strip() == 'Linux aarch64'
    assert 'atomics' in {word for line in Path('/proc/cpuinfo').read_text().splitlines()
                         if line.startswith('Features') for word in line.split()}, 'host needs LSE'
    target, = sys.argv[1:]
    try:
        with tempfile.TemporaryDirectory() as tmp:
            if target == 'workloads':
                workloads(Path(tmp))
            else:
                minimal(Path(tmp), 'aarch64-unknown-linux-gnu' if target == 'controls' else target,
                        controls=target == 'controls')
    except subprocess.CalledProcessError as error:
        sys.stderr.write(error.stderr)
        raise
