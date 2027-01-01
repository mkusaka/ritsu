"""Paired Linux diagnostics. Keep the imposed poll sequence separate from product timing."""
import argparse
from contextlib import ExitStack
import csv
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import time

import baseline as b
from replacement_judge import PLANT_HELD_US, depth_ok, small_load_ok
from swap_checks import help_sample
from replacement_pilot import WINDOW, count_sample

CELL = 'burst-5000-64'
ARMS = ('ritsu', 'tokio', b.CANDIDATE)


def rotate(arms, n):
    i = n % len(arms)
    return arms[i:] + arms[:i]


def counters(raw):
    values = {}
    for line in raw.read_text().splitlines():
        fields = line.split(',')
        if len(fields) >= 5 and fields[4].strip() == '100.00':
            value, unit, event = fields[:3]
            if event == 'task-clock' and unit == 'msec':
                values['cpu_ms'] = float(value)
            elif value.strip().isdecimal():
                values[event] = int(value)
    return values


def available(out):
    # Architected Arm PMUv3 L1D and L2D refills, not cache-to-cache transfers.
    hardware = ['cycles', 'instructions', *(['r03', 'r17'] if b.ARM else ['cache-misses'])]
    events = ['context-switches', 'cpu-migrations', 'task-clock']
    for event in hardware:
        raw = out / f'probe-{event}.log'
        result = subprocess.run(['perf', 'stat', '-x,', '-o', raw, '-e', event, '--', 'true'])
        if result.returncode == 0 and counters(raw).get(event):
            events.append(event)
    return ','.join(events)


def replay(exe, arm, cpus, events, raw):
    server = b.defaults.Child(cpus[0], 'perf', 'stat', '-x,', '--no-big-num', '-o', raw, '-e', events,
                              '--', exe, arm, *cpus[0])
    try:
        address = server.expect('listening')[0][0].split(':')
        with ExitStack() as stack:
            def connect():
                stream = stack.enter_context(socket.create_connection(tuple(address), timeout=5))
                stream.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
                return stream

            streams = [connect() for _ in range(64)]
            start = [connect(), connect()]
            for _ in start:
                server.expect('ready')
            packets = [bytes([1, i]) + bytes(62) for i in range(64)]
            expected = [bytes(1) + packet[1:] for packet in packets]
            begin = time.monotonic_ns()
            late = []
            for batch in range(10_000):
                target = begin + batch * 1_000_000
                while (now := time.monotonic_ns()) < target:
                    pass
                late.append(now - target)
                indices = [(batch * 5 + j) % 64 for j in range(5)]
                for i in indices:
                    streams[i].sendall(packets[i])
                for worker in start:
                    worker.sendall(b'x')
                for i in indices:
                    if streams[i].recv(64, socket.MSG_WAITALL) != expected[i]:
                        raise b.defaults.Failure('incorrect replay echo')
            polls, changes = zip(*(map(int, server.expect('done')[0]) for _ in start))
            if sum(polls) != 50_000 or sum(changes) != (49_936 if arm == 'alternate' else 0):
                raise b.defaults.Failure('wrong poll sequence')
            if server.process.wait(timeout=10):
                raise b.defaults.Failure('replay failed')
            return sum(polls), dict(counters(raw), migrations=sum(changes), launch_p99_us=sorted(late)[9899] / 1000)
    finally:
        if server.process.poll() is None:
            server.close()


def collect(args, scratch, cpus, events, record):
    before = b.CANDIDATE + '+744885b6'
    arms = (*ARMS, before) if args.direct else ARMS
    prototypes = tuple(arm for arm in arms if b.is_prototype(arm))
    if not args.direct:
        exe = scratch / 'replay'
        b.run('rustc', f'+{b.RUST}', '--edition=2024', '-O', 'perf/sticky_replay.rs', '-o', exe)
        os.sched_setaffinity(0, cpus[1])
        for n in range(5):
            for arm in rotate(('fixed', 'alternate'), args.host + n):
                raw = args.out / f'replay-{arm}-{n}.log'
                record('replay', arm, n, 'perf', lambda: replay(exe, arm, cpus, events, raw))
    b.run('cargo', f'+{b.RUST}', 'build', '--release', '--locked', '--bin', 'server', '--bin', 'multicore_client', cwd=b.HOME)
    if args.direct:
        b.run('git', 'diff', '--exit-code', '744885b6', '--', 'crates', 'perf/baseline', 'Cargo.lock', 'Cargo.toml')
        b.run('git', 'apply', 'perf/sticky-direct.patch')
    try:
        if args.direct:
            subprocess.run(['cargo', f'+{b.RUST}', 'test', '--locked', '-p', 'ritsu-core-proto', '--features',
                            'replacement-candidate', '--test', 'runtime', '--test', 'blocking_wakers', '--',
                            '--test-threads=1'], check=True)
        b.build_prototypes(prototypes)
        b.build_prototypes(prototypes, counters=True)
    finally:
        if args.direct:
            b.run('git', 'apply', '--reverse', 'perf/sticky-direct.patch')
            b.run('git', 'diff', '--exit-code', '--', 'crates')
    cases = [case for case in b.EVERY if case[0] in (CELL, 'burst-5000', 'single-5000-64', 'single-5000')]
    if len(cases) != 4:
        raise SystemExit('need both burst and both single cells')
    burst, = (case for case in cases if case[0] == CELL)
    b.WARM = 500
    for case in cases if args.direct else [burst]:
        for n in range(5 if args.direct else 3):
            for arm in rotate(arms, args.host + n):
                def timed():
                    row = b.socket_sample(case, arm, cpus)
                    if not small_load_ok(dict(row, isolated=True), case[0].startswith('burst')) or row['replies'] != 50_000:
                        raise b.defaults.Failure('invalid light-load timing')
                    return row['replies'], row
                record(case[0], arm, n, 'timing', timed)
    for tool in ('scheduler', 'perf'):
        b.WARM = 0 if tool == 'perf' else 500
        for n in range(3 if args.direct else 1):
            for arm in rotate(prototypes if args.direct or tool == 'scheduler' else arms, args.host + n):
                raw = args.out / f'{arm}-{tool}-{n}.log'
                def measure():
                    replies, row = count_sample(burst, arm, cpus, scratch, tool, raw, command=b.program(
                        'server', arm, counters=tool == 'scheduler'), events=events if tool == 'perf' else None)
                    if tool == 'perf':
                        row.update(counters(raw))
                    return replies, row
                record(CELL, arm, n, tool, measure)
    if not args.direct:
        return
    for cell, quota in [('help-one-cpu', None), ('help-half-cpu', Path(os.environ['BASELINE_SERVER_CGROUP']))]:
        for arm in rotate(prototypes, args.host):
            def held():
                row = help_sample(b.program('probe', arm), b.program('probe', arm + '@0'), cpus[0][:1], 2,
                                  b.HELP_BLOCKS, args.out / f'{cell}-{arm}.log', quota)
                if row['lost'] or row['plant_held_us'] < PLANT_HELD_US or (quota and not row['throttled_us']):
                    raise b.defaults.Failure(f'invalid held probe: {row}')
                return b.HELP_BLOCKS, row
            record(cell, arm, 0, 'help', held)
    for cell in (*b.DEPTH_ONE, *b.DEPTH):
        for n in range(5):
            for arm in rotate(arms, args.host + n):
                def depth():
                    row = b.depth_sample(cell, arm + ('@w1' if cell in b.DEPTH_ONE else ''), cpus)
                    return round(row['per_second'] * WINDOW / 1000), dict(row, valid=int(depth_ok(dict(row, isolated=True))))
                record(cell, arm, n, 'depth', depth)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--host', type=int, choices=(1, 2, 3), required=True)
    parser.add_argument('--out', type=Path, required=True)
    parser.add_argument('--direct', action='store_true', help='pilot the direct return fixture instead of the replay')
    args = parser.parse_args()
    cpus = b.processors()
    server, client = map(b.physical_cpus, cpus)
    if not (server and client and server.isdisjoint(client) and len(cpus[0]) == 2):
        raise SystemExit('need separate physical client and server sets')
    args.out.mkdir(exist_ok=True)
    events = available(args.out)
    (args.out / 'placement.json').write_text(json.dumps(dict(cpus=cpus, events=events, cores=len(server))))
    b.PACED_WINDOW = WINDOW
    failed = False
    with tempfile.TemporaryDirectory() as directory, (args.out / 'samples.csv').open('w', newline='') as file:
        writer = csv.writer(file)
        writer.writerow(('cell', 'arm', 'round', 'tool', 'replies', 'metric', 'value'))

        def record(cell, arm, n, tool, sample):
            nonlocal failed
            try:
                replies, row = sample()
                writer.writerows((cell, arm, n, tool, replies, key, value) for key, value in row.items())
                file.flush()
            except (OSError, b.defaults.Failure, subprocess.SubprocessError) as error:
                print(cell, arm, n, tool, error, flush=True)
                failed = True

        collect(args, Path(directory), cpus, events, record)
    return int(failed)


if __name__ == '__main__':
    raise SystemExit(main())
