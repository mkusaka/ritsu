"""Linux loopback experiment. Rules and units: docs/overload.md."""
import argparse
import asyncio
from collections import Counter
import json
import math
import os
from pathlib import Path
import socket
import subprocess
import time

ARMS = ['new', 'present', 'tokio']
LOADS = [1.2, 2, 10]


def quantile(values, q=0.99):
    return sorted(values)[math.ceil(len(values) * q) - 1] if values else None


def recovery(before, windows):
    if before is not None:
        for i, (a, b) in enumerate(zip(windows, windows[1:])):
            if None not in (a, b) and max(a, b) <= before:
                return i + 2
    return None


async def request(address, storm, idx):
    loop = asyncio.get_running_loop()
    phase = 'connect'
    try:
        async with asyncio.timeout(2):
            with socket.socket() as sock:
                sock.setblocking(False)
                await loop.sock_connect(sock, address)
                phase = 'admission'
                status = await loop.sock_recv(sock, 1)
                if status == b'B':
                    return 'busy'
                if status != b'A':
                    return 'admission_eof' if not status else 'protocol'
                phase = 'request'
                await loop.sock_sendall(sock, b'S' if storm else b'N')
                if storm and idx % 2:
                    return 'left'
                reply = await loop.sock_recv(sock, 1)
                if not reply:
                    return 'request_eof'
                return {b'O': 'ok', b'T': 'deadline'}.get(reply, 'protocol')
    except OSError as error:
        return f'{phase}_{type(error).__name__}_{error.errno}'


async def offer(address, phases):
    """Keep one absolute clock across transitions. Only drain at the very end."""
    loop = asyncio.get_running_loop()
    pending = set()
    buckets = []

    async def one(bucket, idx, due, storm):
        bucket['lag'].append((loop.time() - due) * 1000)
        answer = await request(address, storm, idx)
        bucket['outcomes'][answer] += 1
        if answer == 'ok':
            bucket['ms'].append((loop.time() - due) * 1000)

    start = loop.time()
    for name, rate, seconds in phases:
        bucket = dict(name=name, rate=rate, seconds=seconds, lag=[], ms=[], outcomes=Counter())
        buckets.append(bucket)
        cpu = time.process_time()
        for i in range(rate * seconds):
            due = start + i / rate
            if due > loop.time():
                await asyncio.sleep(due - loop.time())
            task = asyncio.create_task(one(bucket, i, due, name == 'storm'))
            pending.add(task)
            task.add_done_callback(pending.discard)
        start += seconds
        await asyncio.sleep(max(0, start - loop.time()))
        bucket['cpu'] = (time.process_time() - cpu) / seconds
    await asyncio.gather(*pending)
    return [summarize(b) for b in buckets]


def summarize(bucket):
    latencies, lag = bucket.pop('ms'), bucket.pop('lag')
    totals = bucket['outcomes']
    planned = bucket['seconds'] * bucket['rate']
    late = quantile(lag)
    void = (sum(totals.values()) != planned or bucket['cpu'] >= 0.9 or
            late is None or late > 5 or max(lag) > 100 or
            any('OSError' in key for key in totals))
    return dict(**bucket, planned=planned, lag99=late, void=void,
                p99=quantile(latencies), p999=quantile(latencies, .999))


async def snapshot(server):
    server.stdin.write(b'counts\n')
    line = await asyncio.wait_for(server.stdout.readline(), 3)
    counts = list(map(int, line.split()))
    root = Path(f'/proc/{server.pid}')
    mem = {row.split(':')[0]: int(row.split()[1]) for row in (root / 'status').read_text().splitlines()
           if row.startswith(('VmRSS:', 'VmHWM:'))}
    keys = ['tasks', 'places', 'sources', 'timers', 'app_sources', 'app_timers']
    return dict(zip(keys, counts, strict=True), fds=len(list((root / 'fd').iterdir())), **mem)


def returned(base, end):
    return (all(end[k] == v for k, v in base.items() if k not in ('VmRSS', 'VmHWM'))
            and end['VmRSS'] <= base['VmRSS'] + 1024)


async def arm_run(binary, arm, workers, cpus, number):
    server = await asyncio.create_subprocess_exec('taskset', '-c', cpus, binary, arm, str(workers),
            stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE)
    try:
        address = ('127.0.0.1', int(await asyncio.wait_for(server.stdout.readline(), 5)))
        calibration, = await offer(address, [('capacity', workers * 320, 5)])
        rate = round(calibration['outcomes']['ok'] / 5)
        if rate < 2 or calibration['outcomes']['busy'] == 0:
            raise RuntimeError(f'capacity not bracketed: {calibration}')
        await asyncio.sleep(1)
        base = await snapshot(server)
        trials = []
        for factor in LOADS:
            phases = [('before', rate // 2, 10), ('high', round(rate * factor), 20)]
            phases += [('after', rate // 2, 1)] * 20
            before, high, *after = await offer(address, phases)
            back = recovery(before['p99'], [b['p99'] for b in after])
            trials.append(dict(factor=factor, before=before, high=high, after=after,
                               recovered_s=back, memory=await snapshot(server),
                               void=any(b['void'] for b in [calibration, before, high, *after])))
        storm, = await offer(address, [('storm', rate // 2 * 2, 10)])
        await asyncio.sleep(2)
        end = await snapshot(server)
        expected = storm['planned'] // 2
        return dict(arm=arm, workers=workers, round=number, capacity=rate, calibration=calibration,
                    base=base, trials=trials, storm=storm, end=end, returned=returned(base, end),
                    storm_complete=storm['outcomes'] == {'deadline': expected, 'left': expected})
    finally:
        if server.returncode is None:
            server.stdin.write(b'stop\n')
            try:
                await asyncio.wait_for(server.wait(), 5)
            except TimeoutError:
                server.kill()
                await server.wait()
                raise
        if server.returncode:
            raise RuntimeError(f'{arm} exited {server.returncode}')


async def run(args):
    if __package__:
        from .measure import cores
    else:
        from measure import cores
    cpus = [core['cpus'][0] for core in cores()]
    workers = args.workers
    if not 0 < workers < len(cpus):
        raise ValueError('need separate server and client CPUs')
    server = ','.join(map(str, cpus[:workers]))
    os.sched_setaffinity(0, cpus[workers:])
    with open(args.out, 'x') as out:
        for n in range(3 if args.full else 1):
            for arm in ARMS[n:] + ARMS[:n]:
                row = await arm_run(args.binary, arm, workers, server, n + 1)
                print(json.dumps(dict(row, cpus=cpus)), file=out, flush=True)
                report(row)


def report(row):
    print(row['arm'], row['round'], row['capacity'], row['base'], row['end'],
          'returned', row['returned'], 'storm', row['storm']['outcomes'], row['storm']['void'])
    for trial in row['trials']:
        h = trial['high']
        print(trial['factor'], h['outcomes'], h['p99'], h['p999'], trial['recovered_s'],
              trial['memory']['VmHWM'], trial['memory']['VmRSS'], 'void', trial['void'], flush=True)


def rehearse(options, rust):
    if options.rounds != 1:
        raise ValueError('free rehearsal: set rounds=1')
    subprocess.run(['cargo', '+' + rust, 'build', '--locked', '--release', '--features', 'proto',
                    '--manifest-path', 'perf/baseline/Cargo.toml', '--bin', 'overload'],
                   env=dict(os.environ, CARGO_BUILD_JOBS='2', CARGO_INCREMENTAL='0'), check=True)
    options.binary = 'perf/baseline/target/release/overload'
    options.out = options.out / 'overload.jsonl'
    options.full = False
    asyncio.run(run(options))


def compare_runs(root):
    for path in sorted(root.rglob('overload.jsonl')):
        rows = [json.loads(line) for line in path.read_text().splitlines()]
        if [row['arm'] for row in rows] != ARMS:
            raise ValueError(f'incomplete rehearsal: {path}')
        print('```')
        for row in rows:
            report(row)
        print('```')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--workers', type=int, required=True)
    parser.add_argument('--binary', default='perf/baseline/target/release/overload')
    parser.add_argument('--out', default='overload.jsonl')
    parser.add_argument('--full', action='store_true')
    asyncio.run(run(parser.parse_args()))
