"""Linux loopback experiment. Rules and units: docs/overload.md."""
import argparse
import asyncio
from collections import Counter
from concurrent.futures import ProcessPoolExecutor
import json
import math
import multiprocessing
import os
from pathlib import Path
import socket
import subprocess
import time

ARMS = ['new', 'present', 'tokio']
FAIR = ARMS + ['scoped']
LOADS = [1.2, 2, 10]


def quantile(values, q=0.99):
    return sorted(values)[math.ceil(len(values) * q) - 1] if values else None


def recovery(before, windows):
    if before is not None:
        for i, (a, b) in enumerate(zip(windows, windows[1:])):
            if None not in (a, b) and max(a, b) <= 1.1 * before + .10:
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


async def send_slice(address, phases, start, index, clients):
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

    await asyncio.sleep(max(0, start - loop.time()))
    for name, rate, seconds in phases:
        bucket = dict(name=name, rate=rate, seconds=seconds, lag=[], ms=[], outcomes=Counter())
        buckets.append(bucket)
        cpu = time.process_time()
        for i in range(index, rate * seconds, clients):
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
    return buckets


def client(cpu, *args):
    os.sched_setaffinity(0, [cpu])
    return asyncio.run(send_slice(*args))


def merge(parts):
    # Keep the worst client's saturation verdict, not just the aggregate lag.
    bad = any(stalled(p['cpu'], p['lag']) for p in parts)
    first, *others = parts
    for part in others:
        first['outcomes'].update(part['outcomes'])
        first['lag'].extend(part['lag'])
        first['ms'].extend(part['ms'])
        first['cpu'] = max(first['cpu'], part['cpu'])
    result = summarize(first)
    result['void'] |= bad
    return result


async def offer(address, phases, pool, cpus):
    loop = asyncio.get_running_loop()
    if pool is None:
        return [summarize(b) for b in await send_slice(address, phases, loop.time(), 0, 1)]
    # Linux's default event loop uses the system monotonic clock in every process.
    start = loop.time() + 1
    jobs = [loop.run_in_executor(pool, client, cpu, address, phases, start, i, len(cpus))
            for i, cpu in enumerate(cpus)]
    slices = await asyncio.gather(*jobs)
    return [merge(parts) for parts in zip(*slices, strict=True)]


def stalled(cpu, lag):
    return cpu >= 0.9 or not lag or quantile(lag) > 5 or max(lag) > 100


def summarize(bucket):
    latencies, lag = bucket.pop('ms'), bucket.pop('lag')
    totals = bucket['outcomes']
    planned = bucket['seconds'] * bucket['rate']
    late = quantile(lag)
    void = (sum(totals.values()) != planned or stalled(bucket['cpu'], lag) or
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


async def arm_run(binary, arm, workers, cpus, number, pool, clients):
    server = await asyncio.create_subprocess_exec('taskset', '-c', cpus, binary, arm, str(workers),
            stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE)
    try:
        address = ('127.0.0.1', int(await asyncio.wait_for(server.stdout.readline(), 5)))
        calibration, = await offer(address, [('capacity', workers * 320, 5)], pool, clients)
        rate = round(calibration['outcomes']['ok'] / 5)
        if rate < 2 or calibration['outcomes']['busy'] == 0:
            raise RuntimeError(f'capacity not bracketed: {calibration}')
        await asyncio.sleep(1)
        base = await snapshot(server)
        trials = []
        for factor in LOADS:
            phases = [('before', rate // 2, 10), ('high', round(rate * factor), 20)]
            phases += [('after', rate // 2, 1)] * 20
            before, high, *after = await offer(address, phases, pool, clients)
            back = recovery(before['p99'], [b['p99'] for b in after])
            trials.append(dict(factor=factor, before=before, high=high, after=after,
                               recovered_s=back, memory=await snapshot(server),
                               void=any(b['void'] for b in [calibration, before, high, *after])))
        storm, = await offer(address, [('storm', rate // 2 * 2, 10)], pool, clients)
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


def cpu_stream(rate, seconds, cpu, fields):
    ok, busy, refused, lag, worst, wait, tail, extreme = fields
    planned = rate * seconds
    void = (ok + busy != planned or cpu >= .9 or lag > 5_000_000 or worst > 100_000_000)
    return dict(rate=rate, seconds=seconds, planned=planned, outcomes=dict(ok=ok, busy=busy),
                cpu=cpu, lag99=lag / 1e6, lag_max=worst / 1e6, void=void,
                refused_ns=refused / busy if busy else None, wait99=wait / 1e6 if ok else None,
                p99=tail / 1e6 if ok else None, p999=extreme / 1e6 if ok else None)


async def cpu_arm(binary, arm, cpus, iterations):
    server = await asyncio.create_subprocess_exec(
        'taskset', '-c', str(cpus[0]), binary, arm, '1', str(cpus[1]), str(iterations),
        stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE)

    async def read():
        return list(map(int, (await server.stdout.readline()).split()))

    async def measure(phases):
        server.stdin.write((' '.join(f'{r} {s}' for r, s in phases) + '\n').encode())
        windows = []
        for rate, seconds in phases:
            client, worker = await read()
            cpu = client / 1e9 / seconds
            window = cpu_stream(rate, seconds, cpu, await read())
            probe = cpu_stream(50, seconds, cpu, await read())
            window.update(probe=probe, worker=worker / 1e9 / seconds)
            window['void'] |= probe['void']
            windows.append(window)
        return windows

    try:
        async with asyncio.timeout(210):
            iterations, ns = await read()
            calibration, = await measure([(40_000, 5)])
            calibration['void'] |= not 40_000 <= ns <= 60_000
            rate = round(calibration['outcomes']['ok'] / 5)
            if rate < 2 or not calibration['outcomes']['busy']:
                raise RuntimeError(f'capacity not bracketed: {calibration}')
            await asyncio.sleep(1)
            trials = []
            for factor in LOADS:
                phases = [(rate // 2, 10), (round(rate * factor), 20)] + [(rate // 2, 1)] * 20
                before, high, *after = await measure(phases)
                trials.append(dict(factor=factor, before=before, high=high, after=after,
                    recovered_s=recovery(before['p99'], [w['p99'] for w in after]),
                    void=any(w['void'] for w in [calibration, before, high, *after])))
            return dict(arm=arm, workers=1, round=1, iterations=iterations, work_ns=ns,
                        capacity=rate, calibration=calibration, trials=trials)
    finally:
        server.stdin.close()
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
    clients = cpus[workers:workers * 2] if args.full else cpus[workers:workers + 1]
    with open(args.out, 'x') as out, ProcessPoolExecutor(
            len(clients), mp_context=multiprocessing.get_context('spawn')) as executor:
        if args.cpu or args.fair:
            if workers != 1 or args.full:
                raise ValueError('CPU rehearsal needs one worker and one round')
            iterations = 0
            for arm in FAIR if args.fair else ARMS:
                row = await cpu_arm(args.binary, arm, cpus, iterations)
                iterations = row['iterations']
                print(json.dumps(dict(row, cpus=cpus)), file=out, flush=True)
                report(row)
            return
        pool = executor if len(clients) > 1 else None
        for n in range(3 if args.full else 1):
            for arm in ARMS[n:] + ARMS[:n]:
                row = await arm_run(args.binary, arm, workers, server, n + 1, pool, clients)
                print(json.dumps(dict(row, cpus=cpus)), file=out, flush=True)
                report(row)


def report(row):
    if 'work_ns' in row:
        print(row['arm'], row['iterations'], row['work_ns'], row['capacity'])
        for trial in row['trials']:
            print(trial['factor'], trial['high'], 'recovery', trial['recovered_s'],
                  'void', trial['void'], flush=True)
        return
    print(row['arm'], row['round'], row['capacity'], row['base'], row['end'],
          'returned', row['returned'], 'storm', row['storm']['outcomes'], row['storm']['void'])
    for trial in row['trials']:
        h = trial['high']
        print(trial['factor'], h['outcomes'], h['p99'], h['p999'], trial['recovered_s'],
              trial['memory']['VmHWM'], trial['memory']['VmRSS'], 'void', trial['void'], flush=True)


def rehearse(options, rust):
    from baseline import CANDIDATE, CANDIDATES

    if options.rounds != 1:
        raise ValueError('free rehearsal: set rounds=1')
    layouts = [layout for arm, layout in CANDIDATES.items() if arm in options.runtimes]
    if len(layouts) > 1:
        raise ValueError('arrival overload takes one candidate layout per job')
    features = CANDIDATE if layouts else 'proto'
    if layouts:
        os.environ['PROTO_CANDIDATE_LAYOUT'] = layouts[0]
    subprocess.run(['cargo', '+' + rust, 'build', '--locked', '--release', '--features', features,
                    '--manifest-path', 'perf/baseline/Cargo.toml', '--bin', 'overload'],
                   env=dict(os.environ, CARGO_BUILD_JOBS='2', CARGO_INCREMENTAL='0'), check=True)
    options.binary = 'perf/baseline/target/release/overload'
    from replacement_atomic import record
    record(options.out, rust, dict.fromkeys(options.runtimes, options.binary))
    options.out = options.out / 'overload.jsonl'
    options.full = False
    options.cpu = options.only == 'cpu'
    options.fair = options.only == 'fair'
    asyncio.run(run(options))


def compare_runs(root):
    for path in sorted(root.rglob('overload.jsonl')):
        rows = [json.loads(line) for line in path.read_text().splitlines()]
        if [row['arm'] for row in rows] not in (ARMS, FAIR):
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
    parser.add_argument('--cpu', action='store_true')
    parser.add_argument('--fair', action='store_true', help='CPU rehearsal with a fourth, scoped arm')
    asyncio.run(run(parser.parse_args()))
