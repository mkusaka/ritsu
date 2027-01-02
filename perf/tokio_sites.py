"""Free-host companion to tokio_gap: matched builds, user-cycle leaves and exact Rust operation sites."""
import argparse
from collections import Counter
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory

import atomic_sites
import baseline as b
import tokio_gap as gap
from help_cost import prepare
from protocells import archive

BASE = 'f3638d87023f12054bc40a8feaf3cb4d18aa4dcefbc9eb93dac082b1f249ff86'
BEFORE = '46a7227d156c8ed809c30f3f59386b8b72a2ce9e4a2f4a9d23ac868916967c4b'
TARGET = 'aarch64-unknown-linux-gnu'
ARMS = ('tokio', 'stock', 'tokio-std', 'stock-std', 'tokio-lse', 'stock-lse')
CARGO = ['cargo', '+' + b.RUST]


def build(tree, out, trace_only):
    home = tree / 'perf/baseline'
    metadata = json.loads(subprocess.check_output([*CARGO, 'metadata', '--locked', '--format-version=1'], cwd=home))
    assert [p['version'] for p in metadata['packages'] if p['name'] == 'tokio'] == ['1.55.0']
    for arm in (*(ARMS[:2] if trace_only else ARMS), 'clock'):
        opts, env = [], os.environ.copy()
        if not arm.startswith('tokio'):
            opts.extend(['--features', 'proto-candidate'])
        if arm == 'tokio':
            opts.extend(['--bin', 'multicore_client'])
        if arm == 'clock':
            prepare(tree)
        path = home / 'target'
        if '-' in arm:
            # Rebuild std for the control too: separate changing its build from enabling LSE.
            opts.extend(['--target', TARGET, '-Zbuild-std=std,panic_unwind'])
            env.update(RUSTC_BOOTSTRAP='1', RUSTFLAGS='-Ctarget-feature=+lse' if arm.endswith('lse') else '')
            path /= TARGET
        subprocess.run([*CARGO, 'build', '--release', '--locked', '--bin', 'server', *opts],
                       cwd=home, check=True, env=env)
        binary = tree / arm
        shutil.copy2(path / 'release/server', binary)
        asm = subprocess.check_output(['objdump', '-d', binary], text=True)
        with (out / 'builds.txt').open('a') as f:
            print(arm, hashlib.sha256(binary.read_bytes()).hexdigest(), env.get('RUSTFLAGS'),
                  'calls to helpers', sum('bl\t' in line and '<__aarch64_' in line for line in asm.splitlines()),
                  'ldaddal', asm.count('ldaddal'), file=f)
    archive(b.ROOT.parent, BASE, tree, 'crates/ritsu-core-proto/src', 'perf/baseline/src')


def profile(raw):
    script = ['perf', 'script', '-i', raw, '--no-inline', '--show-lost-events', '-F']
    # perf omits symbols and DSOs unless the IP field is also requested.
    text = subprocess.check_output([*script, 'pid,ip,sym,dso'], text=True)
    raw.with_suffix('.leaves').write_text(text)
    lines = text.splitlines()
    pids = subprocess.check_output([*script, 'pid'], text=True).split()
    assert len(set(pids)) == 1 and len(lines) == len(pids) and len(lines) >= 1000
    leaves = Counter()
    for line in lines:
        pid, ip, *rest = line.split(None, 2)
        assert pid == pids[0] and int(ip, 16) >= 0
        leaves[rest[0] if rest else '[unknown]'] += 1
    assert any('::' in name for name in leaves)
    raw.with_suffix('.json').write_text(json.dumps(dict(leaves.most_common()), indent=2))
    raw.unlink()
    return dict(samples=len(lines))


def instrument(tree, out, check):
    sysroot = subprocess.check_output(['rustc', '+' + b.RUST, '--print', 'sysroot'], text=True).strip()
    atomic_sites.counted(tree, CARGO, TARGET, Path(sysroot) / 'lib/rustlib/src/rust/library', check)
    if check:
        return
    raw = out / 'verify.txt'
    subprocess.run([tree / 'counted', 'verify'], env=os.environ | {'ATOMIC_SITES': str(raw)}, check=True)
    counts = atomic_sites.symbolize(tree / 'counted', raw)
    assert {k: v for k, v in counts.items() if v} == dict(
        add=1, load=1, compare_exchange=4, swap=2, lock=1, try_lock=1), counts


def run(tree, host, out, trace_only, lines_only):
    server, client = b.processors()
    cpus = server[:2], client
    assert len(b.physical_cpus(cpus[0])) == 2 and client and b.physical_cpus(cpus[0]).isdisjoint(b.physical_cpus(client))
    b.RELEASE = tree / 'perf/baseline/target/release'
    (out / 'receipt.json').write_text(json.dumps(dict(base=BEFORE if lines_only else BASE, cpus=cpus, host=host,
                                                     after=b.run('git', 'rev-parse', 'HEAD').strip() if lines_only else None)))
    if not lines_only:
        build(tree, out, trace_only)
    failed = False
    with (out / 'samples.jsonl').open('w', buffering=1) as log:
        generic = ('tokio', 'stock', 'clock', 'off')
        pairs = [('pmu', generic)] if trace_only else [('time', ARMS), ('pmu', (*ARMS, 'clock', 'off'))]
        tools = [] if lines_only else [*pairs, ('profile', generic)]
        tools.append(('sites', ('tokio', 'stock')))
        if lines_only:
            tools.append(('sites', ('after',)))
        for tool, arms in tools:
            if tool == 'sites':
                if arms == ('after',):
                    tree = tree / 'after'
                    tree.mkdir()
                    archive(b.ROOT.parent, 'HEAD', tree)
                    b.RELEASE = tree / 'perf/baseline/target/release'
                if lines_only:
                    # One launch cohort definition even for the archived server.
                    archive(b.ROOT.parent, 'HEAD', tree, 'perf/multicore/client.rs')
                instrument(tree, out, False)
            for n in range(5 if tool == 'time' else 2):
                k = (host + n) % len(arms)
                order = arms[k:] + arms[:k]
                for i, arm in enumerate(order + order[::-1] if tool == 'time' else order):
                    raw = out / f'{tool}-{arm}-{n}.txt'
                    try:
                        row = gap.sample(tree, cpus, arm, tool, raw)
                        if tool == 'profile':
                            row.update(profile(raw))
                        if tool == 'sites':
                            row['operations'] = atomic_sites.symbolize(tree / 'counted', raw)
                            counts = row['operations']
                            assert 0 < counts['driver_claim'] <= counts['compare_exchange']
                            if arm == 'after':
                                assert counts['queue_local'] and counts['queue_peer']
                                assert counts['queue_fence'] >= counts['queue_local'] + counts['queue_peer']
                    except (b.defaults.Failure, subprocess.SubprocessError, AssertionError, ValueError) as error:
                        row = dict(valid=False, failure=repr(error))
                        print(tool, arm, row, flush=True)
                    failed |= not row['valid']
                    log.write(json.dumps(dict(tool=tool, arm=arm, n=n, repeat=i // len(arms), **row)) + '\n')
                print(tool, n, flush=True)
    return int(failed)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--host', type=int, choices=range(1, 6))
    parser.add_argument('--out', type=Path)
    parser.add_argument('--check', action='store_true')
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument('--trace-only', action='store_true', help='repeat diagnostics without the timing sweep')
    mode.add_argument('--lines-only', action='store_true', help='count only, including the portable pilot')
    args = parser.parse_args()
    if not args.check and not (args.host and args.out and b.LINUX and b.ARM and os.getenv('GITHUB_ACTIONS') == 'true'
                               and 'atomics' in Path('/proc/cpuinfo').read_text().split()):
        parser.error('need free Linux ARM64 with LSE, --host and --out')
    with TemporaryDirectory(dir='.') as tmp:
        tree = Path(tmp).resolve()
        archive(b.ROOT.parent, BEFORE if args.lines_only else BASE, tree)
        if args.check:
            return instrument(tree, args.out, True)
        return run(tree, args.host, args.out.resolve(), args.trace_only, args.lines_only)


if __name__ == '__main__':
    raise SystemExit(main())
