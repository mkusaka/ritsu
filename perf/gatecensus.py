"""Three-arm protocol hold/drain and matched HTTP/1 overload checks."""
import argparse
import itertools
import json
import os
from pathlib import Path
import platform
import re
import signal
import statistics
import tempfile
import time

from protocells import ARMS, ROOT, build, candidate_layout, git, placement, process, revision

KEYS = 'accepted closed ready replies errors refused timers charged deadlines tasks heap_bytes'.split()


def counts(server):
    print('census', file=server.stdin, flush=True)
    return dict(zip(KEYS, map(int, server.stdout.readline().split(',')), strict=True))


def settle(server, **expected):
    deadline = time.monotonic() + 10
    first = None
    while True:
        row = counts(server)
        if row['errors'] or row['heap_bytes'] < 0:
            raise RuntimeError(f'invalid server census: {row}')
        if all(row[k] == v for k, v in expected.items()):
            return row
        if first is None:
            first = row
        monotonic = ('accepted', 'closed', 'ready', 'replies', 'refused', 'deadlines')
        if time.monotonic() >= deadline or any(row[k] > expected[k] for k in monotonic if k in expected):
            raise RuntimeError(f'expected {expected}, first observed {first}, last observed {row}')
        time.sleep(.01)


def os_counts(proc):
    rollup = (proc / 'smaps_rollup').read_text()
    rss = int(re.search(r'^Rss:\s+(\d+) kB$', rollup, re.M)[1]) * 1024
    links = [os.readlink(fd) for fd in (proc / 'fd').iterdir()]
    return dict(rss_bytes=rss, descriptors=len(links), sockets=sum(p.startswith('socket:[') for p in links))


def sample(built, arm, protocol, workers, n, kind, smoke, cpus, record):
    server_cpu, client_cpu, _ = cpus
    with tempfile.TemporaryDirectory() as tmp:
        cert = Path(tmp) / 'cert.der'
        limit = 10 if kind == 'overload' else max(n, 8)
        with process(built[arm], server_cpu, 'census-server', protocol, cert, str(workers), str(limit), kind) as server:
            port = str(int(server.stdout.readline()))
            with process(built['tokio'], client_cpu, 'census-client', protocol, cert, port, str(n), kind) as client:
                def at(phase, cycle=0, pause=0, **expected):
                    if client.stdout.readline().strip() != phase:
                        raise RuntimeError(f'missing client barrier {phase}')
                    row = settle(server, **expected)
                    if pause:
                        time.sleep(pause)
                        row = settle(server, **expected)
                    if not smoke:
                        row.update(os_counts(Path('/proc') / str(server.pid)))
                    record(dict(phase=phase, cycle=cycle, **row))
                    print('go', file=client.stdin, flush=True)
                    return row

                empty = at('empty', pause=0 if smoke else .25, accepted=8, closed=8, ready=8,
                           replies=8, refused=0, deadlines=0, tasks=0, timers=0, charged=0)

                def check_sockets(row, live):
                    if not smoke and row['sockets'] != empty['sockets'] + live:
                        raise RuntimeError(f'wrong socket descriptor count with {live} live: {empty} -> {row}')

                accepted = replies = 8
                refused = deadlines = 0
                first_drain = None
                for cycle in (1, 2):
                    if kind == 'memory':
                        accepted += n
                        held = dict(accepted=accepted, ready=accepted, closed=accepted - n,
                                    refused=0, deadlines=0, timers=0, charged=0)
                        # In HTTP/1 no request bytes are sent; for H2 allow control traffic to settle.
                        idle = at('idle', cycle, pause=0 if smoke else .25, replies=replies, **held)
                        replies += n
                        warm = at('warm', cycle, pause=0 if smoke else .25, replies=replies, **held)
                        check_sockets(idle, n)
                        check_sockets(warm, n)
                        if min(idle['tasks'], warm['tasks']) < n:
                            raise RuntimeError('missing held protocol tasks')
                        row = at('drained', cycle, pause=0 if smoke else 2, accepted=accepted,
                                 ready=accepted, closed=accepted, replies=replies, refused=0,
                                 deadlines=0, tasks=0, timers=0, charged=0)
                    else:
                        accepted += 10
                        replies += 8
                        refused += n - 10
                        peak = at('peak', cycle, accepted=accepted, ready=accepted, closed=accepted - 10,
                                  replies=replies, refused=refused, deadlines=deadlines, timers=2,
                                  charged=16 * (1 << 20), tasks=10)
                        check_sockets(peak, 10)
                        if peak['heap_bytes'] < peak['charged']:
                            raise RuntimeError('charged response bytes exceed requested heap')
                        recovery_start = time.monotonic()
                        deadlines += 2
                        at('await-deadlines', cycle, accepted=accepted, ready=accepted, closed=accepted,
                           replies=replies, refused=refused, deadlines=deadlines, tasks=0, timers=0, charged=0)
                        at('drained', cycle, accepted=accepted, ready=accepted, closed=accepted,
                           replies=replies, refused=refused, deadlines=deadlines, tasks=0, timers=0, charged=0)
                        for _ in range(2):
                            accepted += 10
                            replies += 10
                            at('recovered-window', cycle, accepted=accepted, ready=accepted, closed=accepted,
                               replies=replies, refused=refused, deadlines=deadlines, tasks=0, timers=0, charged=0)
                        recovery = time.monotonic() - recovery_start
                        if recovery > 20:
                            raise RuntimeError('two healthy windows did not recover within 20 seconds')
                        if not smoke:
                            record(dict(phase='recovery', cycle=cycle, recovery_seconds=recovery))
                        row = at('cycle-end', cycle, pause=0 if smoke else 2, accepted=accepted,
                                 ready=accepted, closed=accepted, replies=replies, refused=refused,
                                 deadlines=deadlines, tasks=0, timers=0, charged=0)
                        if not smoke and first_drain and row['rss_bytes'] > first_drain['rss_bytes'] + (1 << 20):
                            raise RuntimeError('RSS grew more than 1 MiB beyond the first warmed drain')
                    check_sockets(row, 0)
                    # Reactors can allocate persistent polling descriptors on first use.
                    # Connection sockets must all return; total descriptors must stop growing.
                    if not smoke and first_drain and row['descriptors'] != first_drain['descriptors']:
                        raise RuntimeError(f'descriptors changed between complete drains: {first_drain} -> {row}')
                    first_drain = row
                if client.wait():
                    raise RuntimeError('client rejected a reply or close')


def summary(path, kind, rounds):
    rows = [json.loads(line) for line in path.read_text().splitlines()]
    if kind == 'overload':
        return [dict(offered=n, arm=arm, recovery_median_s=statistics.median([
            r['recovery_seconds'] for r in rows if (r['n'], r['arm'], r['phase']) == (n, arm, 'recovery')
        ])) for n, arm in itertools.product((12, 20, 100), ARMS)]
    # Pair slope endpoints within the same arm, round, and hold cycle. Both
    # controls are reported next to the candidate; slopes can be negative.
    index = {(r['protocol'], r['workers'], r['arm'], r['round'], r['cycle'], r['n'], r['phase']): r
             for r in rows}
    summary_rows = []
    cells = sorted({(r['protocol'], r['workers']) for r in rows})
    for (protocol, workers), arm, phase, (lo, hi) in itertools.product(
            cells, ARMS, ('idle', 'warm'), ((0, 1000), (1000, 5000))):
        slopes = dict(protocol=protocol, workers=workers, arm=arm, phase=phase, lo=lo, hi=hi)
        for field in ('heap_bytes', 'rss_bytes'):
            samples = []
            for round_, cycle in itertools.product(range(1, rounds + 1), (1, 2)):
                key = (protocol, workers, arm, round_, cycle)
                low = index[key + (lo, phase)][field]
                high = index[key + (hi, phase)][field]
                samples.append((high - low) / (hi - lo))
            slopes[field + '_per_connection_median'] = statistics.median(samples)
        summary_rows.append(slopes)
    return summary_rows


def timed_out(_signal, _frame):
    raise TimeoutError('server/client sample exceeded 90 seconds')


def main():
    signal.signal(signal.SIGALRM, timed_out)
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('kind', choices=('memory', 'overload'))
    p.add_argument('--candidate', required=True)
    p.add_argument('--prototype', action='store_true', help='screen the opt-in candidate on this exact checkout')
    p.add_argument('--smoke', action='store_true')
    p.add_argument('--host', default='local')
    p.add_argument('--rounds', type=int, default=5)
    p.add_argument('--workers', type=int, choices=(2, 8), help='select one memory worker count per Actions job')
    p.add_argument('--out', type=Path, required=True)
    p.add_argument('--target-dir', type=Path, default=ROOT / 'perf/receive/target')
    args = p.parse_args()
    if not 1 <= args.rounds <= 5:
        p.error('rounds must be 1–5')
    if not args.smoke and (platform.system() != 'Linux' or os.getenv('GITHUB_ACTIONS') != 'true'):
        p.error('use --smoke locally; measurements are for Linux Actions')
    base = git(ROOT, 'rev-parse', 'HEAD')
    paths = ('--', 'crates', 'perf/h2-server') if args.smoke else ()
    if git(ROOT, 'status', '--porcelain', '--untracked-files=no', *paths):
        p.error('runtime and protocol packages must be committed (measurements also require the harness committed)')
    candidate = revision(args.candidate)
    if (base == candidate[1]) != args.prototype:
        p.error('--prototype uses this exact commit; the public replacement must be a different commit')
    if (args.kind == 'memory' and not args.smoke and args.workers is None
            or args.kind == 'overload' and args.workers not in (None, 2)):
        p.error('select --workers 2 or 8 for memory jobs; overload uses two')
    cpus = placement(args.smoke)
    workers = (2, 8) if args.workers is None else (args.workers,)
    cells = (itertools.product(('h1', 'h1-tls', 'ws', 'h2'), workers, (0, 8) if args.smoke else (0, 1000, 5000))
             if args.kind == 'memory' else [('h1', 2, n) for n in (12, 20, 100)])
    rounds = 1 if args.smoke else args.rounds
    metadata = dict(present=base, candidate=candidate[1], arch=platform.machine(),
                    toolchain=os.getenv('BASELINE_RUST', 'stable'), host=args.host, kind=args.kind,
                    smoke=args.smoke, rounds=rounds, workers=args.workers,
                    server_cpus=cpus[0], client_cpu=cpus[1], layout=candidate_layout(args.prototype),
                    mode='prototype' if args.prototype else 'public')
    print(json.dumps(metadata), flush=True)
    target = args.target_dir.resolve()
    target.mkdir(parents=True, exist_ok=True)
    args.out.mkdir(parents=True, exist_ok=True)
    (args.out / 'census-build.json').write_text(json.dumps(metadata, indent=2) + '\n')
    checked = 0
    with tempfile.TemporaryDirectory(dir=target) as tmp, (args.out / f'{args.kind}.jsonl').open('w') as out:
        built = build(candidate, base, target, Path(tmp), args.smoke, census=True, prototype=args.prototype)
        for (protocol, workers, n), rnd in itertools.product(cells, range(1, rounds + 1)):
            order = list(itertools.permutations(ARMS))[(rnd - 1) % 6]
            for arm in order:
                tags = dict(host=args.host, protocol=protocol, workers=workers, n=n, round=rnd, arm=arm)

                def record(row):
                    print(json.dumps({**tags, **row}), file=out, flush=True)

                signal.alarm(90)
                try:
                    sample(built, arm, protocol, workers, n, args.kind, args.smoke, cpus, record)
                except Exception as failure:
                    record(dict(failure=str(failure)))
                    raise RuntimeError(f'{tags}: {failure}') from failure
                finally:
                    signal.alarm(0)
                checked += 1
                print(f'{args.kind} {protocol}/{workers} n={n} round {rnd} {arm}: checked both cycles', flush=True)
    if not args.smoke:
        table = summary(args.out / f'{args.kind}.jsonl', args.kind, rounds)
        (args.out / 'host-summary.json').write_text(json.dumps(table, indent=2) + '\n')
    print(f'{args.kind}: passed {checked} three-arm samples' + (' (debug smoke; no timing)' if args.smoke else ''))


if __name__ == '__main__':
    main()
