"""Paired HTTP/1, WebSocket and TLS proof costs. Only Actions runs timings."""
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
TLS_BEFORE = '835c8ec0fad0482405c0b13e76d45cbeb0b574440d56e64ace944fad64d18d76'
TLS = {'roundtrip-small': 50000, 'roundtrip-16k': 8192,
       'roundtrip-download': 1024, 'roundtrip-upload': 1024, 'roundtrip-fragmented': 8192}


def extract(src, rev, *paths):
    with sp.Popen(['git', 'archive', rev, *paths], stdout=sp.PIPE) as archive:
        sp.run(['tar', '-x', '-C', src], stdin=archive.stdout, check=True)
        assert archive.wait() == 0


def build(root, rev, counts, idle_arm=None):
    src = root / (rev + '-idle' if idle_arm == 'after' else rev)
    env = os.environ.copy()
    if idle_arm == 'after':
        env['RUSTFLAGS'] = env.get('RUSTFLAGS', '') + ' --cfg ritsu_tls_idle'
    src.mkdir()
    extract(src, 'HEAD' if rev == TLS_BEFORE else rev)
    if rev == TLS_BEFORE:
        path = 'crates/ritsu-tls/src'
        shutil.rmtree(src / path)
        extract(src, rev, path)
    shutil.copy('perf/h1cost.rs', src / 'crates/ritsu-tls/examples/h1cost.rs')
    target = src / 'target'
    cargo = ['cargo', '+' + os.getenv('BASELINE_RUST', 'stable')]
    args = ['--locked', '--release', '-p', 'ritsu-tls', '--example', 'h1cost', '--target-dir', target]
    flags = ['--', '--check-cfg=cfg(counts,pipe_counts)']
    if counts:
        module = Path('crates/ritsu-check/tests/memory_support/process.rs')
        (src / module).parent.mkdir(parents=True, exist_ok=True)
        shutil.copy(module, src / module)
        flags.append('--cfg=counts')
        # Older archives have no read counter on the pipe.
        if idle_arm:
            flags.append('--cfg=pipe_counts')
        sp.run(cargo + ['clippy', *args, *flags, '-Dwarnings'], cwd=src, env=env, check=True)
        sp.run(cargo + ['clippy', *args, '--target', 'x86_64-unknown-linux-gnu',
                        *flags[:2], '-Dwarnings'], cwd=src, env=env, check=True)
    sp.run(cargo + ['rustc', *args, *flags], cwd=src, env=env, check=True)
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


def compare(root, rounds, revisions, cases, idle=False):
    print('Revisions', revisions, 'after: --cfg ritsu_tls_idle' if idle else '', flush=True)
    arches = ('X64', 'ARM64') if idle else ('X64',)
    if rounds and (os.getenv('GITHUB_ACTIONS') != 'true' or os.getenv('RUNNER_ARCH') not in arches):
        raise RuntimeError(f'CPU measurements require Actions on {arches}')
    bins = {arm: build(root, rev, not rounds, arm if idle else None)
            for arm, rev in revisions.items()}
    bins['copy'] = shutil.copy(bins['before'], root / 'copy')
    for case in cases:
        iterations = TLS[case] if case in TLS else CASES[case]
        n = min(1000, iterations // 100)
        for arm in revisions:
            binary = bins[arm]
            if not rounds:
                # Separate a one-off cost following the warm-up from work per exchange.
                for count in ([1, n, 2*n] if idle else [n]):
                    values = sp.check_output([binary, case, str(count)], text=True).strip()
                    print(case, arm, 'ops alloc realloc copied:', values.replace('\n', ' '), flush=True)
            if case not in TLS and shutil.which('valgrind'):
                print(case, arm, 'Ir/op:', instructions(binary, case, n, root / 'out'), flush=True)
        if not rounds:
            continue
        metrics = ['CPU', 'p99'] if case in TLS else ['CPU']
        ratios = {metric: [] for metric in metrics}
        for i in range(rounds):
            order = list(revisions) if i % 2 == 0 else list(reversed(revisions))
            order.insert(i % 3, 'copy')
            samples = {}
            for arm in order:
                row = sp.check_output([bins[arm], case, str(iterations)]).split()
                samples[arm] = dict(zip(metrics, map(float, row), strict=True))
            for metric in metrics:
                values = {a: samples[a][metric] for a in order}
                print(case, i, metric, 'ns/op', values, flush=True)
                ratios[metric].append([values[a]/values['before'] for a in ('after', 'copy')])
        for metric, pairs in ratios.items():
            label = f'{case} {metric}' if case in TLS else case
            print(label, 'host medians after/before copy/before',
                  *map(statistics.median, zip(*pairs)), flush=True)


def main(rounds=0, only=None):
    Path('target').mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=Path('target').resolve()) as tmp:
        if only in ('tls', 'tls-idle'):
            head = sp.check_output(['git', 'rev-parse', 'HEAD'], text=True).strip()
            if only == 'tls-idle':
                if os.getenv('CARGO_ENCODED_RUSTFLAGS') or 'ritsu_tls_idle' in os.getenv('RUSTFLAGS', ''):
                    raise RuntimeError('Use a clean control; the driver sets the candidate cfg')
                return compare(Path(tmp), rounds, {'before': head, 'after': head}, TLS, idle=True)
            cases = [case for case in TLS if case != 'roundtrip-fragmented']
            return compare(Path(tmp), rounds, {'before': TLS_BEFORE, 'after': head}, cases)
        if only != 'followup':
            return compare(Path(tmp), rounds, REVS, CASES)
        compare(Path(tmp), rounds, dict(REVS, after='HEAD'), ['ws-125', 'ws-4096', 'ws-1048576', 'chunked'])
        compare(Path(tmp), rounds, {'before': 'a654d9a0aa1d8d97956dd51d4a591664c1b70b26acbd7fd67765e439b95949d8',
                                    'after': '7b915438eaae6bca82c1ecc8671fcc22d20d06301d6e3fb4c667a20ff4a47717'}, ['chunked'])


if __name__ == '__main__':
    main()
