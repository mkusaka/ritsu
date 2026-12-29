"""Paired Linux HTTP/2 pilot; --smoke checks replay without reporting times."""
import contextlib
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
def process(binary, cpus, *args):
    cmd = ['taskset', '-c', cpus] if cpus else []
    with subprocess.Popen([*cmd, binary, *args], text=True, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE) as proc:
        try:
            yield proc
        finally:
            if proc.poll() is None:
                proc.kill()
            proc.wait()


def barrier(proc, label, server, smoke):
    if proc.stdout.readline().strip() != label:
        raise RuntimeError('missing ' + label)
    counts = None if smoke else (snapshot(server), snapshot(proc))
    print('go', file=proc.stdin, flush=True)
    return counts


def sample(binary, arm, script, tls, smoke):
    with tempfile.TemporaryDirectory(dir=binary.parent) as folder:
        cert = str(Path(folder) / 'cert') if tls else '-'
        with process(binary, None if smoke else '0', arm, cert, '1') as server:
            port = str(int(server.stdout.readline()))
            with process(binary, None if smoke else '1-3', 'client', port, cert, script) as client:
                before = barrier(client, 'ready', server, smoke)
                after = barrier(client, 'done', server, smoke)
                n, ns, p50, p99, tail, lag = map(int, client.stdout.readline().split(','))
                _, c, s, r, rate, _ = script.split(',')
                if client.wait() or server.poll() is not None or n != int(c)*int(s)*int(r):
                    raise RuntimeError('incomplete replay')
                if smoke:
                    return
                client_cpu, _, _, busiest = delta(after[1], before[1])
                cpu, reads, writes, _ = delta(after[0], before[0])
                seconds = ns / 1e9
                valid = (client_cpu < 1.6 * seconds and busiest < 0.9 * seconds
                         and (not int(rate) or lag < 5000))
                return [n / seconds, cpu / n, p99, reads / n, writes / n,
                        p50, tail, lag, client_cpu / seconds, busiest / seconds, int(valid)]


def timeout(*_):
    raise TimeoutError('sample exceeded 120 s')


def main():
    if sys.argv[1:] not in ([], ['--smoke']):
        sys.exit('usage: python3 perf/h2.py [--smoke]')
    smoke = bool(sys.argv[1:])
    target = Path(os.environ.get('CARGO_TARGET_DIR', ROOT / 'target')).resolve()
    subprocess.run(['cargo', '+stable', 'build', '--manifest-path', ROOT / 'perf/receive/Cargo.toml',
                    '--bin', 'h2bench', '--locked', '--target-dir', target,
                    *([] if smoke else ['--release'])], check=True)
    binary = target / ('debug' if smoke else 'release') / 'h2bench'
    signal.signal(signal.SIGALRM, timeout)
    if smoke:
        for arm in ARMS:
            for tls in (False, True):
                for script in ['small,2,2,2,0,1', 'upload,1,1,1,0,1', 'mixed,1,2,2,100,2']:
                    signal.alarm(120)
                    sample(binary, arm, script, tls, True)
                    signal.alarm(0)
            # A controller that leaves at the warmup barrier must not start a run.
            signal.alarm(120)
            with process(binary, None, arm, '-', '1') as server:
                port = str(int(server.stdout.readline()))
                aborted = subprocess.run([binary, 'client', port, '-', SCRIPTS[0]],
                                         input='', capture_output=True, text=True, timeout=30)
                if not aborted.returncode or 'controller closed' not in aborted.stderr:
                    raise RuntimeError('unexpected controller shutdown result')
            signal.alarm(0)
        return
    out = csv.writer(sys.stdout, lineterminator='\n')
    out.writerow('cell tls round arm rps cpu_s_per_req p99_us reads_per_req writes_per_req p50_us p999_us lag99_us client_cores max_client_core valid'.split())
    for cell, script in enumerate(SCRIPTS, 1):
        for tls in (0, 1):
            pairs = []
            for i in range(1, 8):
                rows = {}
                for arm in ARMS if i % 2 else ARMS[::-1]:
                    signal.alarm(120)
                    try:
                        row = sample(binary, arm, script, tls, False)
                    except (RuntimeError, ValueError, OSError) as e:
                        print('void', cell, tls, i, arm, e, file=sys.stderr)
                        row = [0] * 11
                    finally:
                        signal.alarm(0)
                    rows[arm] = row
                    out.writerow([cell, tls, i, arm, *row])
                    sys.stdout.flush()
                if all(row[-1] for row in rows.values()):
                    pairs.append(list(zip(rows['ritsu'], rows['tokio'])))
            if len(pairs) == 7:
                ratios = [statistics.median(a/b for a, b in col) if all(a and b for a, b in col)
                          else None for col in zip(*pairs)]
                print('paired', cell, tls, ratios[:5], file=sys.stderr)


if __name__ == '__main__':
    main()
