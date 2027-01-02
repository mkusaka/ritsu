"""Xeon diagnostic for single-5000-64. Never feed these samples to the gate."""
from bisect import bisect_left, bisect_right
from collections import defaultdict
import csv
import json
from pathlib import Path
import subprocess

from busy_worker import keep_guest_cpus_awake
from defaults import Failure
from quota_trace import Trace, analyze
from swap_checks import help_sample


def last(times, end):
    at = bisect_right(times, end)
    return times[at - 1] if at else None


class Single(Trace):
    def extra_probes(self, tids):
        self.events = defaultdict(list)
        waking = ' || '.join(f'args.pid == {tid}' for tid in tids)
        entering = ' || '.join(f'tid == {tid}' for tid in tids)
        return f'''
tracepoint:sched:sched_waking /{waking}/ {{
    printf("D %llu %d\\n", nsecs(monotonic), args.pid);
}}
tracepoint:syscalls:sys_enter_epoll_wait, tracepoint:syscalls:sys_enter_epoll_pwait* /{entering}/ {{
    printf("E %llu %d\\n", nsecs(monotonic), tid);
}}
'''

    def record(self, kind, ns, tid):
        self.events[kind, tid].append(ns)

    def report(self, rows, client, computes, switches, wakes, epoll, threads):
        runs = defaultdict(list)
        for points in switches.values():
            for ns, _, tid, _ in points:
                runs[tid].append(ns)
        for times in (*runs.values(), *self.events.values()):
            times.sort()
        looks = sorted(t for tid, info in threads.items() if info['name'].startswith('ritsu-proto-loo') for t in runs[int(tid)])
        # Keep absolute clock readings. A missing edge is not a zero-duration handoff.
        plants = defaultdict(list)
        for ns, _, tid, kind in sorted(computes):
            plants[tid].append((ns, kind))
        found = 0
        with (self.path / 'requests.csv').open('w', newline='') as file:
            out = csv.writer(file)
            out.writerow('seq send ready enter waking runnable running exit wake poll read end waiter worker look plant_ns'.split())
            for seq, row in rows.items():
                end, latency, _ = client[seq]
                tid, worker, _, ready, wake, poll, _, read_cost, _ = row[7:]
                read = poll + read_cost
                exit_ns = last(epoll[tid], wake) if tid else None
                enter = last(self.events['E', tid], exit_ns) if exit_ns and exit_ns >= ready else None
                run = last(runs[tid], exit_ns) if enter else None
                active = last(wakes[tid], run) if run else None
                waking = last(self.events['D', tid], active) if active else None
                # Only attribute a switch if the entire wake belongs to this wait and request.
                if not (waking and ready <= waking and enter <= waking):
                    waking = active = run = None
                if not enter:
                    exit_ns = None
                spans = plants[worker]
                at = bisect_left(spans, (read,))
                delay = 0
                if at + 1 < len(spans) and spans[at + 1][0] <= end:
                    (a, begin), (b, finish) = spans[at:at + 2]
                    if (begin, finish) != ('B', 'E') or b - a < 1_000_000:
                        raise Failure('bad planted interval')
                    delay = b - a
                    found += 1
                out.writerow((seq, end - latency, ready, enter, waking, active, run, exit_ns,
                              wake if tid else None, poll, read, end, tid, worker, last(looks, end), delay))
        if self.path.name == 'plant' and not found:
            raise Failure('no planted spike joined between frame read and reply')


def measure(b, options):
    arms = ('ritsu', 'tokio', b.CANDIDATE)
    if options.workers != 2 or options.window != 10000 or options.runtimes != arms:
        raise SystemExit('single-trace requires two workers, 10000 ms and ritsu,tokio,proto-candidate')
    out = options.out
    if '6975P-C' not in Path('/proc/cpuinfo').read_text():
        print('Not a Xeon 6975P-C; keeping the host receipt only.')
        return
    server, client = b.processors()
    siblings = b.physical_cpus(server)
    if len(siblings) != 1 or siblings & b.physical_cpus(client) or len(client) != 2:
        raise Failure('expected separate SMT cores')
    (out / 'placement.json').write_text(json.dumps(dict(server=server, client=client, siblings=sorted(siblings))))
    case = next(c for c in b.BALANCE if c[0] == 'single-5000-64')
    cargo = ('cargo', f'+{b.RUST}', 'build', '--release', '--locked', '--bin', 'server', '--bin', 'multicore_client')
    b.run(*cargo, cwd=b.HOME)
    b.build_prototypes(arms)
    failed = False
    with (out / 'samples.jsonl').open('w') as file:
        def sample(label, arm, number, trace=None, mode='plain'):
            nonlocal failed
            try:
                place = (server, client if label in ('A', 'B') else client[:1])
                row = b.socket_sample((*case[:-1], mode), arm, place, trace=trace)
                if trace:
                    (trace.path / 'traced.json').write_text(json.dumps(row))
                    analyze(trace.path, row['latency_samples'], cpus=server, diagnostic=trace)
                if mode == 'plain' and not (4950 <= row['per_second'] <= 5050 and row['near'] <= .05
                                            and row['launch_p99_us'] <= 100 and row['sent'] == row['latency_samples']):
                    raise Failure(f'invalid load: {row}')
            except (Failure, subprocess.SubprocessError) as error:
                failed = True
                row = {'error': str(error)}
            print(json.dumps(dict(arm=arm, label=label, round=number, **row)), file=file, flush=True)

        # A and B are labels only: identical command, binary, workers and CPU set.
        order = [(copy, arm) for copy in ('A', 'B') for arm in arms]
        for n in range(options.rounds):
            start = (options.host + n) % len(order)
            for label, arm in order[start:] + order[:start]:
                sample(label, arm, n)
        held = help_sample(b.program('probe', b.CANDIDATE), None, server[:1], 2, b.HELP_BLOCKS, out / 'held.log')
        (out / 'held.json').write_text(json.dumps(held))
        failed |= bool(held['lost'] or held['held_p99_us'] > 3000)
        b.run(*cargo, '--features', 'quota-trace', '--target-dir', b.TRACE_BUILD, cwd=b.HOME)
        b.build_prototypes(arms, counters=True, trace=True)
        b.PACED_WINDOW = 2000  # Within the kernel ring capture, including the 500 ms warmup.
        sample('plant', b.CANDIDATE, 0, Single(out / 'plant', server, client[:1], client[1]), 'spike200')
        for n in range(3):
            for arm in arms[n:] + arms[:n]:
                sample('short', arm, n)
                sample('trace', arm, n, Single(out / f'{arm}-{n}', server, client[:1], client[1]))
                with keep_guest_cpus_awake(server):
                    sample('awake', arm, n)
    return failed
