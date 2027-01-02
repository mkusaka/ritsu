"""Count the current archive's proto-lazy task path on Linux, not elapsed time."""
import os
from pathlib import Path
import runpy
import shutil
import statistics
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[2]
COST = runpy.run_path(str(ROOT / 'perf/cost-map.py'))


def run(*args, **kwargs):
    return subprocess.check_output(args, cwd=ROOT, text=True, **kwargs)


def sample(binary, code, operation, n):
    with tempfile.TemporaryDirectory() as directory:
        profile = Path(directory) / 'profile'
        run('valgrind', '-q', '--tool=callgrind', '--dump-instr=yes', '--error-exitcode=97',
            f'--callgrind-out-file={profile}', binary, 'proto', 'inside', operation, '1', '1',
            env=os.environ | {'BENCH_COUNT': str(n)})
        with profile.open() as lines:
            own, _, rmw, _ = COST['callgrind'](lines, code)
        return own.total(), rmw.total()


def main(directory):
    target = Path(os.environ.get('CARGO_TARGET_DIR', ROOT / 'perf/baseline/target')).resolve()
    # The cost-map parser matches this object name and absolute instruction addresses.
    binary = Path(directory) / 'cost-work'
    common = ['--manifest-path', 'perf/baseline/Cargo.toml', '--locked', '--release',
              '--features', 'proto-lazy', '--target-dir', target]
    run('cargo', 'rustc', *common, '--bin', 'bench', '--', '-C', 'relocation-model=static',
        '-C', 'link-arg=-no-pie')
    shutil.copy(target / 'release/bench', binary)
    run('cargo', 'build', *common, '--bin', 'counts')
    print(run(target / 'release/counts', 'memory', 'proto'), end='')
    rss = [float(run(binary, 'proto', 'memory', 'trivial')) for _ in range(3)]
    assert min(rss) > 0, 'expected Linux VmRSS'
    print('RSS bytes/task:', rss, 'median:', statistics.median(rss))
    asm = run('objdump', '-dw', '--no-show-raw-insn', '--demangle=rust', binary)
    code = COST['disassemble'](asm.splitlines())
    for operation in ('spawn-1', 'yield-1'):
        n = 10_000
        before, after = (sample(binary, code, operation, count) for count in (n, 2 * n))
        ir, rmw = [(y - x) / n for x, y in zip(before, after)]
        assert ir > rmw > 0, (before, after)
        print(operation, before, after, 'Ir/op:', ir, 'RMW/op:', rmw)


if __name__ == '__main__':
    with tempfile.TemporaryDirectory() as scratch:
        main(scratch)
