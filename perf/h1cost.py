"""Paired HTTP/1 proof costs. Only Actions runs the CPU arm."""
import os
from pathlib import Path
import re
import shutil
import statistics
import subprocess as sp
import tempfile

REVS = {'before': '25b88bb14e99366d4e53e05235c8edd274b64fe9d7d2032b5756334348c9bea8',
        'after': 'b1b7600bd746e4380691485bc5d4f94e3302d0fbdcd204904f935f3bd3ca3f88'}
CASES = {'get': 500000, 'pipeline': 62500, 'chunked': 250000, 'body': 8192,
         'client': 50000, 'ws-125': 2000000, 'ws-4096': 500000, 'ws-1048576': 2048,
         'tls-125': 50000, 'tls-16384': 8192}


def build(root, rev, counts):
    src = root / rev
    src.mkdir()
    with sp.Popen(['git', 'archive', rev], stdout=sp.PIPE) as archive:
        sp.run(['tar', '-x', '-C', src], stdin=archive.stdout, check=True)
        assert archive.wait() == 0
    shutil.copy('perf/h1cost.rs', src / 'crates/ritsu-tls/examples/h1cost.rs')
    target = src / 'target'
    cargo = ['cargo', '+' + os.getenv('BASELINE_RUST', 'stable')]
    args = ['--locked', '--release', '-p', 'ritsu-tls', '--example', 'h1cost', '--target-dir', target]
    flags = ['--', '--check-cfg=cfg(counts)'] + (['--cfg=counts'] if counts else [])
    if counts:
        sp.run(cargo + ['clippy', *args, *flags, '-Dwarnings'], cwd=src, check=True)
        sp.run(cargo + ['clippy', *args, '--target', 'x86_64-unknown-linux-gnu',
                        *flags[:2], '-Dwarnings'], cwd=src, check=True)
    sp.run(cargo + ['rustc', *args, *flags], cwd=src, check=True)
    return target / 'release/examples/h1cost'


def instructions(binary, case, n, out):
    # Same 2N - N subtraction as baseline.instruction_counts.
    def total(count):
        sp.check_output(['valgrind', '-q', '--tool=callgrind', f'--callgrind-out-file={out}',
                         binary, case, str(count)])
        if case == 'chunked' and count == 2*n:
            text = sp.check_output(['callgrind_annotate', '--threshold=100', '--show-percs=no', out], text=True)
            for line in text.splitlines():
                if 'ritsu_http_proto' in line and re.match(r'^\s*[\d,]+\s', line):
                    print('chunked 2N', line.split(' [')[0][:175])
        return int(re.search(r'^(?:summary|totals): (\d+)', out.read_text(), re.M)[1])
    return (total(2*n) - total(n)) / (n * (8 if case == 'pipeline' else 1))


def compare(root, rounds, revisions, cases):
    print('Revisions', revisions, flush=True)
    if rounds and (os.getenv('GITHUB_ACTIONS') != 'true' or os.getenv('RUNNER_ARCH') != 'X64'):
        raise RuntimeError('CPU measurements require x64 Actions')
    bins = {arm: build(root, rev, not rounds) for arm, rev in revisions.items()}
    bins['copy'] = shutil.copy(bins['before'], root / 'copy')
    for case in cases:
        iterations = CASES[case]
        n = min(1000, iterations // 100)
        for arm in revisions:
            binary = bins[arm]
            if not rounds:
                values = sp.check_output([binary, case, str(n)], text=True).strip()
                print(case, arm, 'ops alloc realloc copied:', values, flush=True)
            if shutil.which('valgrind'):
                print(case, arm, 'Ir/op:', instructions(binary, case, n, root / 'out'), flush=True)
        if not rounds:
            continue
        ratios = []
        for i in range(rounds):
            order = list(revisions) if i % 2 == 0 else list(reversed(revisions))
            order.insert(i % 3, 'copy')
            cpu = {a: float(sp.check_output([bins[a], case, str(iterations)])) for a in order}
            print(case, i, 'CPU ns/op', cpu, flush=True)
            ratios.append([cpu[a]/cpu['before'] for a in ('after', 'copy')])
        print(case, 'host medians after/before copy/before', *map(statistics.median, zip(*ratios)), flush=True)


def main(rounds=0, followup=False):
    Path('target').mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=Path('target').resolve()) as tmp:
        if not followup:
            return compare(Path(tmp), rounds, REVS, CASES)
        compare(Path(tmp), rounds, dict(REVS, after='HEAD'), ['ws-125', 'ws-4096', 'ws-1048576', 'chunked'])
        compare(Path(tmp), rounds, {'before': 'a654d9a0aa1d8d97956dd51d4a591664c1b70b26acbd7fd67765e439b95949d8',
                                    'after': '7b915438eaae6bca82c1ecc8671fcc22d20d06301d6e3fb4c667a20ff4a47717'}, ['chunked'])


if __name__ == '__main__':
    main()
