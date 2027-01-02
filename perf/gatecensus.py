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
MEMORY_CYCLES = 2
OVERLOAD_CYCLES = 6
LIVE_BUDGET = 8 << 10
RSS_BUDGET = 1 << 20


class LiveGrowth(RuntimeError):
    pass


def check_live(first, row):
    for key in ('heap_bytes', 'client_heap_bytes'):
        growth = row[key] - first[key]
        if growth > LIVE_BUDGET:
            raise LiveGrowth(f'{key} grew {growth} bytes since the first full drain')


class HeldGrowth(RuntimeError):
    pass


def check_rss(name, rss, free):
    # Free allocator pages step up whenever an arena has to grow for another body, which can
    # happen at any drain. Without them the first full drain is the reference. Two late
    # drains distinguish sustained growth from a single reading.
    held = [r - f for r, f in zip(rss, free, strict=True)]
    if min(held[-2:]) > held[0] + RSS_BUDGET:
        raise HeldGrowth(f'{name} without free allocator pages stayed more than 1 MiB above the first full drain: '
                         f'{held}, RSS {rss}')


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


def rss_bytes(proc):
    rollup = (proc / 'smaps_rollup').read_text()
    return int(re.search(r'^Rss:\s+(\d+) kB$', rollup, re.M)[1]) * 1024


def os_counts(proc):
    links = [os.readlink(fd) for fd in (proc / 'fd').iterdir()]
    return dict(rss_bytes=rss_bytes(proc), descriptors=len(links), sockets=sum(p.startswith('socket:[') for p in links))


def sample(built, arm, protocol, workers, n, kind, smoke, cpus, record, plant=None):
    server_cpu, client_cpu, *_ = cpus
    cycles = OVERLOAD_CYCLES if kind == 'overload' else MEMORY_CYCLES
    with tempfile.TemporaryDirectory() as tmp:
        cert = Path(tmp) / 'cert.der'
        limit = 10 if kind == 'overload' else max(n, 8)
        with process(built[arm], server_cpu, 'census-server', protocol, cert, str(workers), str(limit), kind) as server:
            port = str(int(server.stdout.readline()))
            with process(built['tokio'], client_cpu, 'census-client', protocol, cert, port, str(n), kind,
                         str(cycles)) as client:
                def at(phase, cycle=0, pause=0, **expected):
                    label, _, heap = client.stdout.readline().strip().partition(',')
                    if label != phase or not heap or int(heap) < 0:
                        raise RuntimeError(f'invalid client census at {phase}: {label},{heap}')
                    if phase == 'cycle-end' and (plant == 'plant-census-leak' and cycle > 1
                                                 or plant == 'plant-foreign-leak' and cycle == 4):
                        print(plant, file=server.stdin, flush=True)
                    row = settle(server, **expected)
                    if pause:
                        time.sleep(pause)
                        row = settle(server, **expected)
                    row['client_heap_bytes'] = int(heap)
                    if not smoke:
                        row.update(os_counts(Path('/proc') / str(server.pid)))
                        row['client_rss_bytes'] = rss_bytes(Path('/proc') / str(client.pid))
                        if phase == 'cycle-end':
                            print('allocator-free', file=server.stdin, flush=True)
                            row['free_bytes'] = int(server.stdout.readline())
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
                drains = []
                for cycle in range(1, cycles + 1):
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
                    check_sockets(row, 0)
                    if drains:
                        first = drains[0]
                        # Reactor descriptors may be lazy, but cannot grow between full drains.
                        if not smoke and row['descriptors'] != first['descriptors']:
                            raise RuntimeError(f'descriptors changed between complete drains: {first} -> {row}')
                        if kind == 'overload':
                            check_live(first, row)
                    drains.append(row)
                if client.wait():
                    raise RuntimeError('client rejected a reply or close')
                if kind == 'overload' and not smoke:
                    check_rss('server', [row['rss_bytes'] for row in drains], [row['free_bytes'] for row in drains])
                    # The client never holds a large buffer, so all of its RSS counts.
                    check_rss('client', [row['client_rss_bytes'] for row in drains], [0] * len(drains))


def summary(path, kind, rounds):
    rows = [json.loads(line) for line in path.read_text().splitlines()]
    if kind == 'overload':
        result = []
        for n, arm in itertools.product((12, 20, 100), ARMS):
            cell = [r for r in rows if (r['n'], r['arm']) == (n, arm)]
            free = [max(r['free_bytes'] for r in cell if r['round'] == rnd and r['phase'] == 'cycle-end')
                    for rnd in range(1, rounds + 1)]
            result.append(dict(
                offered=n, arm=arm,
                recovery_median_s=statistics.median(r['recovery_seconds'] for r in cell if r['phase'] == 'recovery'),
                free_peak_median_bytes=statistics.median(free), free_peak_max_bytes=max(free)))
        return result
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
            for round_, cycle in itertools.product(range(1, rounds + 1), range(1, MEMORY_CYCLES + 1)):
                key = (protocol, workers, arm, round_, cycle)
                low = index[key + (lo, phase)][field]
                high = index[key + (hi, phase)][field]
                samples.append((high - low) / (hi - lo))
            slopes[field + '_per_connection_median'] = statistics.median(samples)
        summary_rows.append(slopes)
    return summary_rows


def leak_control(built, smoke, cpus, record):
    controls = [('plant-census-leak', '16 KiB leak', LiveGrowth, 'heap_bytes ')]
    if not smoke:
        # One late step outside the Rust allocator: invisible to live heap, so only the RSS rule can see it.
        controls.append(('plant-foreign-leak', '8 MiB foreign leak', HeldGrowth, 'server '))
    for plant, name, expected, prefix in controls:
        signal.alarm(90)
        try:
            sample(built, 'present', 'h1', 2, 12, 'overload', smoke, cpus,
                   lambda row: record(dict(plant=plant, **row)), plant=plant)
        except expected as failure:
            result = str(failure)
            if not result.startswith(prefix):
                raise
            record(dict(plant=plant, expected_failure=result))
            print(f'overload planted {name} rejected: {result}', flush=True)
        else:
            raise RuntimeError(f'overload screen accepted the planted {name}')
        finally:
            signal.alarm(0)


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
                    cycles=OVERLOAD_CYCLES if args.kind == 'overload' else MEMORY_CYCLES,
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
        from replacement_atomic import record
        record(args.out, metadata['toolchain'], built)
        if args.kind == 'overload':
            with (args.out / 'overload-leak-control.jsonl').open('w') as control:
                leak_control(built, args.smoke, cpus, lambda row: print(json.dumps(row), file=control, flush=True))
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
                print(f"{args.kind} {protocol}/{workers} n={n} round {rnd} {arm}: "
                      f"checked {metadata['cycles']} cycles", flush=True)
    if not args.smoke:
        table = summary(args.out / f'{args.kind}.jsonl', args.kind, rounds)
        (args.out / 'host-summary.json').write_text(json.dumps(table, indent=2) + '\n')
    print(f'{args.kind}: passed {checked} three-arm samples' + (' (debug smoke; no timing)' if args.smoke else ''))


if __name__ == '__main__':
    main()
