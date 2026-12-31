"""Small idle, restart and after-rest cells for the existing baseline driver."""
import contextlib
import math
import os
from pathlib import Path
import selectors
import resource
import socket
import subprocess
import time

import defaults

CASES = ('idle-empty', 'idle-sockets-and-timers', 'burst-after-rest', 'lifecycle')


def nearest(values, part):
    return sorted(values)[math.ceil(part * len(values)) - 1]


def snapshot(pid):
    root = Path(f'/proc/{pid}')
    threads = {}
    for task in (root / 'task').iterdir():
        ran, _, slices = map(int, (task / 'schedstat').read_text().split())
        text = (task / 'status').read_text()
        switches = int(text.split('\nvoluntary_ctxt_switches:', 1)[1].split()[0])
        threads[task.name] = (ran, slices, switches)
    rss = int((root / 'status').read_text().split('\nVmRSS:', 1)[1].split()[0])
    return threads, rss


def rates(before, after, wall):
    first, rss = before
    last, final = after
    if first.keys() != last.keys():
        raise defaults.Failure('thread population changed during the sample')
    metrics = ('cpu_ns', 'activations', 'voluntary')
    row = {key + '_per_second': sum(last[tid][i] - first[tid][i] for tid in first) / wall
           for i, key in enumerate(metrics)}
    row['cpu_ms_per_second'] = row.pop('cpu_ns_per_second') / 1e6
    return dict(row, rss_before_kib=rss, rss_after_kib=final)


def idle(command, cpus, workers, count, window, smoke):
    child = defaults.Child(cpus, *command, 'idle-sockets', count, workers)
    try:
        ready, _ = child.expect('ready')
        if ready != [str(count)]:
            raise defaults.Failure(f'expected {count} idle connections, got {ready}')
        row = dict(registered=count)
        if not smoke:
            time.sleep(0.5)
            before = snapshot(child.process.pid)
            start = time.monotonic()
            time.sleep(window / 1000)
            after = snapshot(child.process.pid)
            row.update(rates(before, after, time.monotonic() - start))
        child.process.stdin.close()
        if child.process.wait(timeout=4):
            raise defaults.Failure('idle runtime failed to shut down')
        return row
    finally:
        child.close()


def lifecycle(command, cpus, workers, smoke):
    count = 2 if smoke else 100
    child = defaults.Child(cpus, *command, 'lifecycle-smoke' if smoke else 'lifecycle', count, workers)
    try:
        done, lines = child.expect('done')
        cycles = [tuple(map(int, line[1:])) for line in lines if line[0] == 'cycle']
        if (done != [str(count)] or len(cycles) != (0 if smoke else count)
                or any(len(cycle) != 2 or min(cycle) <= 0 for cycle in cycles)
                or child.process.wait(timeout=4)):
            raise defaults.Failure('incomplete runtime lifecycle sample')
        row = dict(cycles=count)
        if not smoke:
            for name, values in zip(('start', 'shutdown'), zip(*cycles), strict=True):
                row.update({name + '_p99_us': nearest(values, .99) / 1000, name + '_max_us': max(values) / 1000})
        return row
    finally:
        child.close()


def exchange(peers, frame, timed):
    """One write to every socket before reading any. Observe completions, not peer order."""
    with selectors.DefaultSelector() as selector:
        for peer in peers:
            selector.register(peer, selectors.EVENT_READ, bytearray())
        started = time.monotonic_ns() if timed else 0
        for peer in peers:
            peer.sendall(frame)
        sent = time.monotonic_ns() if timed else 0
        complete = []
        deadline = time.monotonic() + 2
        while selector.get_map():
            ready = selector.select(timeout=max(0, deadline - time.monotonic()))
            if not ready:
                raise defaults.Failure('burst reply timed out')
            for key, _ in ready:
                reply, peer = key.data, key.fileobj
                piece = peer.recv(len(frame) - len(reply))
                if not piece:
                    raise defaults.Failure('burst reply ended early')
                reply.extend(piece)
                if len(reply) == len(frame):
                    if reply[1:] != frame[1:]:  # byte zero is the server's worker ID
                        raise defaults.Failure('wrong burst reply')
                    selector.unregister(peer)
                    if timed:
                        complete.append((time.monotonic_ns() - started) / 1000)
        if timed:
            return complete[0], complete[-1], (sent - started) / 1000


def quota_command(command, path, native=True):
    writer = 'sudo tee' if native else 'tee'
    script = f'printf "%s\\n" "$$" | {writer} "$1/cgroup.procs" >/dev/null; shift; exec "$@"'
    return ['bash', '-ec', script, 'quota-server', path, *command]


def quota_stats(path, pid):
    if str(pid) not in (path / 'cgroup.procs').read_text().split():
        raise defaults.Failure('server is outside its measurement cgroup')
    stats = dict(line.split() for line in (path / 'cpu.stat').read_text().splitlines())
    return {name: int(stats[name]) for name in ('nr_periods', 'nr_throttled', 'throttled_usec')}


def burst(command, cpus, workers, smoke, quota=None):
    child = defaults.Child(cpus[0], *command, workers, 64, 'plain')
    original = os.sched_getaffinity(0) if cpus[1] else None
    try:
        address, _ = child.expect('listening')
        if quota is not None:
            quota_stats(quota, child.process.pid)
        host, port = address[0].split(':')
        if original is not None:
            os.sched_setaffinity(0, cpus[1][:1])
        with contextlib.ExitStack() as stack:
            peers = [stack.enter_context(socket.create_connection((host, int(port)), timeout=2)) for _ in range(8)]
            for peer in peers:
                peer.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
            exchange(peers, bytes(64), False)
            if not smoke:
                before = snapshot(child.process.pid)
                wall, cpu = time.monotonic(), time.process_time()
            results = []
            count = 2 if smoke else 100
            for number in range(1, count + 1):
                if not smoke:
                    time.sleep(.1)
                results.append(exchange(peers, bytes([number]) * 64, not smoke))
            row = dict(replies=8 * count)
            if not smoke:
                first, last, send = zip(*results, strict=True)
                elapsed = time.monotonic() - wall
                row.update(burst_first_p99_us=nearest(first, .99), burst_last_p99_us=nearest(last, .99),
                           burst_max_us=max(last), burst_send_p99_us=nearest(send, .99),
                           client_cpu_share=(time.process_time() - cpu) / elapsed)
                row.update(rates(before, snapshot(child.process.pid), elapsed))
        child.send('quit')
        if child.process.wait(timeout=4):
            raise defaults.Failure('burst server failed to stop')
        return row
    finally:
        if original is not None:
            os.sched_setaffinity(0, original)
        child.close()


def help_waits(text, blocks):
    """The waits of the short tasks of `probe help`, what they are made of, and the work done beside them."""
    *rounds, (lost, turns, time_ns, throttled) = [tuple(map(int, line.split())) for line in text.splitlines()]
    if len(rounds) + lost != blocks:
        raise defaults.Failure(f'{len(rounds)} short tasks ran and {lost} did not, of {blocks}')
    if lost or not turns:
        return dict(lost=lost or blocks)  # A computing task without a turn is lost progress as well.
    wait = [ns / 1000 for ns, _, _ in rounds]
    held = [max(0, w - out) for w, (_, out, _) in zip(wait, rounds, strict=True)]
    free = [max(0, h - 100 * n) for h, (_, _, n) in zip(held, rounds, strict=True)]
    return dict(blocks=blocks, lost=0, p50_us=nearest(wait, .5), p99_us=nearest(wait, .99), max_us=max(wait),
                held_p50_us=nearest(held, .5), held_p99_us=nearest(held, .99), free_p99_us=nearest(free, .99),
                free_max_us=max(free), throttled_us=throttled, turns=turns, per_second=turns * 1e9 / time_ns)


def help_sample(probe, plant, cpus, workers, blocks, raw, quota=None, work='help'):
    """One sample, and for a prototype a short one without its mutual looks, whose loss it has to find."""
    def once(command, blocks, raw):
        command = [*command, work, blocks, workers]
        if quota is not None:
            command = quota_command(['env', f'HELP_CPU_STAT={quota / "cpu.stat"}', *command], quota)
        used = resource.getrusage(resource.RUSAGE_CHILDREN)
        text = subprocess.run(['taskset', '-c', ','.join(map(str, cpus)), *map(str, command)], check=True, text=True,
                              stdout=subprocess.PIPE, timeout=blocks + 60).stdout
        now = resource.getrusage(resource.RUSAGE_CHILDREN)
        raw.write_text(text)
        return help_waits(text, blocks), sum(now[:2]) - sum(used[:2])

    row, used = once(probe, blocks, raw)
    if not row['lost']:
        row['cpu_us'] = used * 1e6 / row['turns']
    if plant:
        planted, _ = once(plant, 40, raw.with_suffix('.plant'))
        row['plant_held_us'] = planted.get('held_p50_us', 1e9)
    return row


def sample(case, cpus, probe, server, workers, window, smoke):
    if case == 'lifecycle':
        return lifecycle(probe, cpus[0], workers, smoke)
    if case == 'burst-after-rest':
        return burst(server, cpus, workers, smoke)
    return idle(probe, cpus[0], workers, 0 if case == 'idle-empty' else 64, window, smoke)
