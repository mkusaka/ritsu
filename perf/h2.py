"""Paired Linux HTTP/2 pilot; --smoke checks replay without reporting times."""
import argparse
import contextlib
import itertools
import csv
import os
from pathlib import Path
import signal
import statistics
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
SCRIPTS = Path(__file__).with_suffix('.csv').read_text().splitlines()
ARMS = ('tokio', 'ritsu')
BURST = 'small,1,100,{},10000,100'


def snapshot(proc):
    base = Path('/proc') / str(proc.pid)
    # Worker threads live across both snapshots. Avoid tick rounding on short cells.
    cpu = {p.parent.name: int(p.read_text().split()[0]) for p in
           (base / 'task').glob('*/schedstat')}
    io = dict(line.split(': ') for line in (base / 'io').read_text().splitlines())
    return cpu, int(io['syscr']), int(io['syscw'])


def delta(after, before):
    ticks, reads, writes = after
    if ticks.keys() != before[0].keys():
        raise RuntimeError('thread population changed')
    times = [(t - before[0][k]) / 1e9 for k, t in ticks.items()]
    return sum(times), reads - before[1], writes - before[2], max(times)


@contextlib.contextmanager
def process(binary, cpus, *args, env=None):
    cmd = ['taskset', '-c', cpus] if cpus else []
    with subprocess.Popen([*cmd, binary, *args], text=True, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, env=env) as proc:
        try:
            yield proc
        finally:
            if proc.poll() is None:
                proc.kill()
            proc.wait()


def barrier(proc, label, server, smoke, profile=None, on_ready=None):
    if proc.stdout.readline().strip() != label:
        raise RuntimeError('missing ' + label)
    if on_ready and label == 'ready':
        on_ready(proc.pid)
    if profile and label == 'ready':
        profile.start(server.pid)
    counts = None if smoke else (snapshot(server), snapshot(proc))
    if profile and label == 'done':
        profile.stop()
    print('go', file=proc.stdin, flush=True)
    return counts


def sample(binary, arm, script, tls, smoke, native=False, profile=None):
    with tempfile.TemporaryDirectory(dir=binary.parent) as folder:
        cert = str(Path(folder) / 'cert') if tls else '-'
        with process(binary, None if smoke else '0', arm, cert, '1', *(['matched'] if native else [])) as server:
            port = str(int(server.stdout.readline()))
            with process(binary, None if smoke else '1-3', 'client', port, cert, script) as client:
                before = barrier(client, 'ready', server, smoke, profile)
                after = barrier(client, 'done', server, smoke, profile)
                n, ns, p50, p99, tail, lag = map(int, client.stdout.readline().split(','))
                name, c, s, r, rate, _ = script.split(',')
                if name == 'idle':
                    c = 1  # The connection column counts only idle peers here.
                if client.wait() or server.poll() is not None or n != int(c)*int(s)*int(r):
                    raise RuntimeError('incomplete replay')
                burst = script == BURST.format(r)
                if burst and not (ns > 0 and 0 < p50 <= p99 <= tail and lag >= 0):
                    raise RuntimeError('invalid burst summary')
                if smoke:
                    return
                client_cpu, _, _, busiest = delta(after[1], before[1])
                cpu, reads, writes, _ = delta(after[0], before[0])
                seconds = ns / 1e9
                valid = ((not burst or cpu > 0)
                         and client_cpu < 1.6 * seconds and busiest < 0.9 * seconds
                         and (not int(rate) or lag < 5000))
                return [n / seconds, cpu / n, p99, reads / n, writes / n,
                        p50, tail, lag, client_cpu / seconds, busiest / seconds, int(valid)]


def timeout(*_):
    raise TimeoutError('sample exceeded 120 s')


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--smoke', action='store_true')
    parser.add_argument('--native', action='store_true')
    parser.add_argument('--burst100', action='store_true')
    parser.add_argument('--profile', action='store_true')
    args = parser.parse_args()
    if args.profile:
        if not args.native or args.burst100:
            parser.error('--profile requires --native without --burst100')
        import h2_profile
        scripts = ['download1m,1,1,4096,0,1', 'upload,1,1,4096,0,1', 'reply125,1,1,131072,0,1']
        if not args.smoke:
            os.environ['CARGO_PROFILE_RELEASE_DEBUG'] = '1'
    smoke = args.smoke
    arms = (*ARMS, 'native') if args.native else ARMS
    if not args.profile:
        scripts = (ROOT / 'perf/h2-native.csv').read_text().splitlines() if args.native else SCRIPTS
    if args.burst100:
        if not args.native:
            parser.error('--burst100 requires --native')
        arms = ('tokio', 'duplicate', 'native')
        scripts = [BURST.format(2 if smoke else 512)]
    runtimes = {arm: 'tokio' if arm == 'duplicate' else arm for arm in arms}
    target = Path(os.environ.get('CARGO_TARGET_DIR', ROOT / 'target')).resolve()
    toolchain = os.environ.get('BASELINE_RUST', 'stable')
    subprocess.run(['cargo', '+' + toolchain, 'build', '--manifest-path', ROOT / 'perf/receive/Cargo.toml',
                    '--bin', 'h2bench', '--locked', '--target-dir', target,
                    *([] if smoke else ['--release'])], check=True)
    binary = target / ('debug' if smoke else 'release') / 'h2bench'
    signal.signal(signal.SIGALRM, timeout)
    if smoke:
        checks = ['small,2,2,2,0,1', 'upload,1,1,1,0,1']
        checks += ['download1m,1,1,1,0,1', 'idle,2,1,2,0,1'] if args.native else ['mixed,1,2,2,100,2']
        if args.burst100:
            checks = scripts
        if args.profile:
            h2_profile.self_check()
            checks = [s.split(',')[0] + ',1,1,1,0,1' for s in scripts]
        for arm in arms:
            for tls in (False, True):
                for script in checks:
                    signal.alarm(120)
                    sample(binary, runtimes[arm], script, tls, True, args.native)
                    signal.alarm(0)
            # A controller that leaves at the warmup barrier must not start a run.
            signal.alarm(120)
            with process(binary, None, runtimes[arm], '-', '1') as server:
                port = str(int(server.stdout.readline()))
                aborted = subprocess.run([binary, 'client', port, '-', SCRIPTS[0]],
                                         input='', capture_output=True, text=True, timeout=30)
                if not aborted.returncode or 'controller closed' not in aborted.stderr:
                    raise RuntimeError('unexpected controller shutdown result')
            signal.alarm(0)
            print('smoke passed:', arm, 'plain + TLS, controller shutdown', file=sys.stderr)
        return
    if args.profile:
        for script, tls, arm in itertools.product(scripts, (False, True), arms):
            print(script, 'TLS' if tls else 'plain', arm, flush=True)
            signal.alarm(120)
            with tempfile.TemporaryDirectory() as folder, contextlib.ExitStack() as stack:
                profile = h2_profile.Profile(Path(folder), stack)
                row = sample(binary, arm, script, tls, False, True, profile)
                profile.report(int(script.split(',')[3]), row[1] * 1e6)
            signal.alarm(0)
        return
    out = csv.writer(sys.stdout, lineterminator='\n')
    out.writerow('cell tls round arm rps cpu_s_per_req p99_us reads_per_req writes_per_req p50_us p999_us lag99_us client_cores max_client_core valid'.split())
    orders = list(itertools.permutations(arms))
    for cell, script in enumerate(scripts, 1):
        for tls in (0, 1):
            pairs = []
            for i in range(1, 8):
                rows = {}
                for arm in orders[(i - 1) % len(orders)]:
                    signal.alarm(120)
                    try:
                        row = sample(binary, runtimes[arm], script, tls, False, args.native)
                    except (RuntimeError, ValueError, OSError) as e:
                        print('void', cell, tls, i, arm, e, file=sys.stderr)
                        row = [0] * 11
                    finally:
                        signal.alarm(0)
                    rows[arm] = row
                    out.writerow([cell, tls, i, arm, *row])
                    sys.stdout.flush()
                if all(row[-1] for row in rows.values()):
                    pairs.append(rows)
            if len(pairs) == 7:
                comparisons = [('native', 'tokio'), ('duplicate', 'tokio')] if args.burst100 else [
                    (arms[-1], ref) for ref in arms[:-1]]
                for candidate, ref in comparisons:
                    columns = zip(*(zip(row[candidate], row[ref]) for row in pairs))
                    ratios = [statistics.median(a/b for a, b in col) if all(a and b for a, b in col)
                              else None for col in columns]
                    label = [f'{candidate}/{ref}'] if args.native else []
                    print('paired', cell, tls, *label, ratios[:7 if args.burst100 else 5], file=sys.stderr)


if __name__ == '__main__':
    main()
