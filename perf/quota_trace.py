"""Join TCP readiness, read wake/poll and Linux scheduling by request."""
import bisect
from collections import Counter, defaultdict
import json
import math
from pathlib import Path
import platform
import re
import struct
import subprocess
import time

from defaults import Failure

RECORD = struct.Struct('<QQIHBx')  # monotonic ns, sequence, TID, peer port, kind


def probes(cpus, port, tids, end_action=''):
    def known(field):
        return ' || '.join(f'{field} == {tid}' for tid in tids)

    epoll_wait = '' if platform.machine() == 'aarch64' else 'tracepoint:syscalls:sys_exit_epoll_wait,'
    return f'''
BEGIN {{ printf("start\\n"); }}
tracepoint:sched:sched_switch /{' || '.join(f'cpu == {cpu}' for cpu in cpus)}/ {{
    printf("S %llu %d %d %lld %d\\n", nsecs(monotonic), args.prev_pid, args.next_pid, args.prev_state, cpu);
}}
tracepoint:sched:sched_wakeup /{known('args.pid')}/ {{
    printf("A %llu %d\\n", nsecs(monotonic), args.pid);
}}
{epoll_wait}
tracepoint:syscalls:sys_exit_epoll_pwait* /{known('tid')}/ {{
    printf("I %llu %d %ld\\n", nsecs(monotonic), tid, args.ret);
}}
tracepoint:syscalls:sys_exit_futex /{known('tid')}/ {{
    printf("F %llu %d %ld\\n", nsecs(monotonic), tid, args.ret);
}}
tracepoint:syscalls:sys_enter_sched_yield /{known('tid')}/ {{
    printf("Y %llu %d\\n", nsecs(monotonic), tid);
}}
kprobe:sock_def_readable /((struct sock *)arg0)->__sk_common.skc_num == {port}/ {{
    $remote = ((struct sock *)arg0)->__sk_common.skc_dport;
    printf("K %llu %u\\n", nsecs(monotonic), bswap($remote));
}}
interval:s:5 {{ exit(); }}
END {{ {end_action} printf("end\\n"); }}
'''


class Trace:
    end_action = ''

    def __init__(self, path, server, client, tracer):
        if not server or not client or set(server) & set(client) or tracer in server:
            raise Failure('trace needs separate server and client CPUs and an off-server tracer')
        self.path = path.resolve()
        self.path.mkdir()
        self.server, self.tracer = tuple(server), tracer
        self.process = None

    def threads(self, stage, pid):
        result = {}
        for thread in Path(f'/proc/{pid}/task').iterdir():
            fields = (thread / 'status').read_text()
            result[int(thread.name)] = dict(
                name=(thread / 'comm').read_text().strip(),
                allowed=re.search(r'^Cpus_allowed_list:\s+(\S+)', fields, re.M)[1],
                schedstat=list(map(int, (thread / 'schedstat').read_text().split())),
                switches=[int(value) for value in re.findall(r'\b(?:non)?voluntary_ctxt_switches:\s+(\d+)', fields)],
            )
        (self.path / f'{stage}-threads.json').write_text(json.dumps(result, indent=2) + '\n')
        return result

    def counts(self, stage, lines):
        (self.path / f'{stage}-counts.txt').write_text('\n'.join(' '.join(line) for line in lines) + '\n')

    def extra_probes(self, tids):
        return ''

    def start(self, pid, port):
        tids = self.threads('before', pid)
        source = self.path / 'kernel.bt'
        source.write_text(probes(self.server, port, tids, self.end_action) + self.extra_probes(tids))
        self.launch(source)

    def launch(self, source):
        with (self.path / 'kernel.txt').open('w') as out, (self.path / 'kernel.err').open('w') as err:
            self.process = subprocess.Popen(['sudo', '-n', 'taskset', '-c', str(self.tracer), 'env',
                                             'BPFTRACE_PERF_RB_PAGES=256', 'bpftrace', '-q', '-B', 'line', str(source)],
                                            stdout=out, stderr=err, start_new_session=True)
        with (self.path / 'kernel.txt').open() as out:
            deadline = time.monotonic() + 15
            while time.monotonic() < deadline and self.process.poll() is None:
                if out.readline() == 'start\n':
                    return
                time.sleep(.01)
        raise Failure(f'quota trace did not attach; see {self.path.name}/kernel.err')

    def finish(self):
        if self.process is None:
            return
        try:
            status = self.process.wait(timeout=7)
        except subprocess.TimeoutExpired:
            subprocess.run(['sudo', '-n', 'kill', '-KILL', '--', f'-{self.process.pid}'], check=False)
            self.process.wait(timeout=2)
            raise Failure('quota trace did not exit') from None
        err = (self.path / 'kernel.err').read_text()
        if status or re.search(r'\blost\b|\bdropped\b', err, re.I):
            raise Failure(f'incomplete kernel trace; see {self.path.name}/kernel.err')


class Intervals:
    def __init__(self, intervals):
        self.starts, self.ends, self.total = [], [], [0]
        for start, end in intervals:
            self.starts.append(start)
            self.ends.append(end)
            self.total.append(self.total[-1] + end - start)

    def before(self, t):
        n = bisect.bisect_right(self.ends, t)
        return self.total[n] + (max(t - self.starts[n], 0) if n < len(self.starts) else 0)

    def between(self, start, end):
        return self.before(end) - self.before(start)


def schedule(switches, wakes, tids, sleeps=None):
    """Validate each CPU's timeline, then pair each thread's slices across migrations."""
    slices, idle, running, waiting, unknown = (defaultdict(list) for _ in range(5))
    for cpu, points in switches.items():
        first, previous, _, state = points[0]
        if previous in tids:
            slices[previous].append((first, first, state))
        for (start, _, tid, _), (end, previous, _, state) in zip(points, points[1:]):
            if previous != tid or end <= start:
                raise Failure(f'discontinuous sched_switch trace on CPU {cpu}')
            if tid in tids:
                slices[tid].append((start, end, state))
            if tid == 0:
                idle[cpu].append((start, end))
    lower = max(points[0][0] for points in switches.values())
    for tid, spans in slices.items():
        spans.sort()
        running[tid] = [(start, end) for start, end, _ in spans]
        first = spans[0][0]
        if lower < first:
            at = bisect.bisect_left(wakes[tid], lower)
            if at < len(wakes[tid]) and wakes[tid][at] <= first:
                waiting[tid].append((wakes[tid][at], first))
            else:
                unknown[tid].append((lower, first))
        for (_, departed, state), (start, _, _) in zip(spans, spans[1:]):
            if departed > start:
                raise Failure(f'overlapping CPU slices for thread {tid}')
            if departed == start:
                continue
            if state in (0, 256):  # R and R+ (preempted, TASK_REPORT_MAX)
                runnable = departed
            else:
                at = bisect.bisect_left(wakes[tid], departed)
                if at == len(wakes[tid]) or wakes[tid][at] > start:
                    # An unseen wake is not evidence of runnable or asleep time.
                    unknown[tid].append((departed, start))
                    continue
                runnable = wakes[tid][at]
                if sleeps is not None:
                    sleeps.append((tid, departed, runnable, start))
            waiting[tid].append((runnable, start))
    return tuple({key: Intervals(spans) for key, spans in states.items()}
                 for states in (running, waiting, unknown, idle))


def percentile(values, fraction):
    return sorted(values)[math.ceil(fraction * len(values)) - 1]


def request_rows(path, ready, waiting, unknown, tids, lower, upper):
    events, client = defaultdict(list), {}
    for file in path.glob('server-*.bin'):
        for ns, seq, tid, port, kind in RECORD.iter_unpack(file.read_bytes()):
            events[port].append((ns, seq, tid, chr(kind)))
    for file in path.glob('client-*.tsv'):
        for line in file.read_text().splitlines():
            seq, end, latency, *lag = map(int, line.split())
            if seq in client:
                raise Failure('repeated client request identity')
            client[seq] = end, latency, lag[0] if lag else 0
    rows = {}
    for port, records in events.items():
        if not port:
            continue
        arrivals = ready[port]
        polls, seen, previous = [], [], 0
        for ns, seq, tid, kind in sorted(records):
            if kind in ('W', 'P'):
                (polls if kind == 'P' else seen).append((ns, tid))
                continue
            at = bisect.bisect_right(arrivals, previous)
            previous = ns
            if seq in client and polls and at < len(arrivals):
                end, latency, lag = client[seq]
                start = end - latency
                if lower <= start <= start + lag <= arrivals[at] <= ns <= end <= upper:
                    r = arrivals[at]
                    # If an in-flight poll saw readiness without suspending, its delay is zero.
                    p, poller = next(((p, worker) for p, worker in polls if p >= r), (r, tid))
                    w, waker = next(((w, worker) for w, worker in seen if r <= w <= p), (p, None))
                    empty = Intervals([])
                    endpoints = ((poller, w if waker is not None else r, p),)
                    if waker is not None:
                        endpoints += ((waker, r, w),)
                    if any(worker not in tids or unknown.get(worker, empty).between(a, b)
                           for worker, a, b in endpoints):
                        polls, seen = [], []
                        continue
                    if waker is None:
                        # Already scheduled, or no matching socket wake. Do not assign a role.
                        pre_cpu = role = queue = 0
                        post_cpu = waiting.get(poller, empty).between(r, p)
                        unnotified = p - r - post_cpu
                    else:
                        pre_cpu = waiting.get(waker, empty).between(r, w)
                        post_cpu = waiting.get(poller, empty).between(w, p)
                        role, queue, unnotified = w - r - pre_cpu, p - w - post_cpu, 0
                    rows[seq] = (latency, pre_cpu, role, post_cpu, queue, unnotified,
                                 latency - (p - r) - lag, waker, poller, lag, r, w, p,
                                 r - start - lag, ns - p, end - ns)
            polls, seen = [], []
    return rows, client, events[0]


def analyze(path, expected, *, cpus=None, replay=None, diagnostic=None):
    ready, wakes, switches, epoll, futex = (defaultdict(list) for _ in range(5))
    waits, yields = Counter(), Counter()
    returns = []
    trace = [line.strip() for line in (path / 'kernel.txt').read_text().splitlines() if line.strip()]
    starts, ends = trace.count('start'), trace.count('end')
    if starts != 1 or ends != 1 or trace.index('start') >= trace.index('end'):
        raise Failure(f'missing or invalid kernel trace boundaries (start={starts}, end={ends})')
    # bpftrace drains per-CPU buffers independently of the BEGIN/END records.
    for line in trace:
        if line in ('start', 'end'):
            continue
        kind, *fields = line.split()
        if diagnostic is not None and kind == 'N':
            diagnostic.task_identity(*line.split(maxsplit=4)[1:])
            continue
        if diagnostic is not None and kind in ('D', 'E'):
            diagnostic.record(kind, *map(int, fields))
            continue
        if kind not in ('K', 'A', 'I', 'F', 'Y', 'S'):
            raise Failure(f'unknown kernel record {line!r}')
        ns, key, *rest = map(int, fields)
        if kind == 'K':
            ready[key].append(ns)
        elif kind == 'A':
            wakes[key].append(ns)
        elif kind == 'I':
            if replay is not None:
                returns.append((ns, key, rest[0]))
            waits[(key, 'events' if rest[0] > 0 else 'timeout' if rest[0] == 0 else 'error')] += 1
            if rest[0] > 0:
                epoll[key].append(ns)
        elif kind == 'F':
            futex[key].append(ns)
        elif kind == 'Y':
            yields[key] += 1
        else:
            next_tid, state, *cpu = rest
            switches[cpu[0] if cpu else 0].append((ns, key, next_tid, state))
    if cpus is not None and set(switches) != set(cpus):
        raise Failure('missing or unexpected server CPU in sched_switch events')
    if not switches or any(len(points) < 2 for points in switches.values()):
        raise Failure('missing sched_switch events')
    for points in (*wakes.values(), *ready.values(), *switches.values(), *epoll.values(), *futex.values()):
        points.sort()
    lower, upper = max(p[0][0] for p in switches.values()), min(p[-1][0] for p in switches.values())
    if lower >= upper:
        raise Failure('server CPU trace windows do not overlap')
    threads = json.loads((path / 'before-threads.json').read_text())
    after = json.loads((path / 'after-threads.json').read_text())
    if threads.keys() != after.keys():
        raise Failure('server thread population changed during trace')
    tids = set(map(int, threads))
    if replay is not None and len(switches) != 1:
        raise Failure('the handoff replay requires one server CPU')
    sleeps = [] if replay is not None else None
    running, waiting, unknown, idle = schedule(switches, wakes, tids, sleeps)
    rows, client, computes = request_rows(path, ready, waiting, unknown, tids, lower, upper)
    if len(client) != expected or not client:
        raise Failure(f'client clock log contains {len(client)} of {expected} latency samples')
    ordered = sorted(client, key=lambda seq: client[seq][1])
    cohort = ordered[math.ceil(.99 * len(ordered)) - 1:math.ceil(.995 * len(ordered))]
    tail = [rows[seq] for seq in cohort if seq in rows]
    if len(rows) < .995 * expected or len(tail) < .99 * len(cohort):
        raise Failure(f'request joins {len(rows)}/{expected}, p99 band {len(tail)}/{len(cohort)}')
    if diagnostic is not None:
        diagnostic.report(rows, client, computes, switches, wakes, epoll, threads)
    first = min(end - d for end, d, _ in client.values())
    last = max(end for end, _, _ in client.values())
    if replay is not None:
        return replay(rows, computes, switches=next(iter(switches.values())), sleeps=sleeps,
                      threads=threads, returns=sorted(returns), first=first, last=last)
    summary, compute = {}, {}
    for text, info in threads.items():
        tid = int(text)
        use = running.get(tid, Intervals([]))
        spans = [end - start for start, end in zip(use.starts, use.ends) if first <= start <= end <= last]
        picks = sorted(mark for mark in computes if mark[2] == tid and first <= mark[0] <= last)
        spans_compute = [(a, b) for (a, _, _, kind), (b, _, _, next_kind) in zip(picks, picks[1:])
                         if kind == 'B' and next_kind == 'E']
        spent = sum(use.between(a, b) for a, b in spans_compute)
        wall = [b - a for a, b in spans_compute]
        active = [use.between(a, b) for a, b in spans_compute]
        compute[tid] = Intervals(spans_compute)
        summary[text] = dict(name=info['name'], cpu_us=use.between(first, last) / 1000,
                             slices=len(spans), slice_p50_us=percentile(spans, .5) / 1000 if spans else 0,
                             slice_p99_us=percentile(spans, .99) / 1000 if spans else 0,
                             polls=sum(r[8] == tid for r in rows.values()), wakes=sum(r[7] == tid for r in rows.values()),
                             compute_polls=len(spans_compute), compute_cpu_us=spent / 1000, os_yields=yields[tid],
                             compute_wall_p99_us=percentile(wall, .99) / 1000 if wall else 0,
                             compute_active_p99_us=percentile(active, .99) / 1000 if active else 0,
                             unknown_off_cpu_intervals=len(unknown[tid].starts) if tid in unknown else 0,
                             epoll={k: waits[tid, k] for k in ('events', 'timeout', 'error')})
    names = ('end_to_end', 'cpu_before_wake', 'ready_to_wake_other', 'cpu_after_wake', 'wake_to_poll_other',
             'no_matching_wake_other', 'outside_ready_to_poll')
    parts = {f'trace_p99_band_{name}_us': sum(row[i] for row in tail) / len(tail) / 1000 for i, name in enumerate(names)}
    stats = dict(parts, trace_joined=len(rows), trace_p99_band_joined=len(tail),
                 trace_p99_band_no_wake=sum(row[7] is None for row in tail))
    empty = Intervals([])
    stats['trace_p99_band_counted_launch_us'] = sum(row[9] for row in tail) / len(tail) / 1000
    # These partition outside_ready_to_poll rather than adding to it.
    for at, name in enumerate(('exchange_start_to_ready', 'poll_to_frame_read', 'frame_read_to_client'), 13):
        stats[f'trace_p99_band_{name}_us'] = sum(row[at] for row in tail) / len(tail) / 1000
    stats['trace_p99_band_waker_compute_wall_us'] = sum(compute.get(row[7], empty).between(row[10], row[11])
                                                       for row in tail) / len(tail) / 1000
    stats['trace_p99_band_poller_compute_wall_us'] = sum(compute.get(row[8], empty).between(row[11], row[12])
                                                        for row in tail) / len(tail) / 1000

    def last_event(times, start, end):
        at = bisect.bisect_right(times, end)
        return times[at - 1] if at and times[at - 1] >= start else None

    stats['trace_p99_band_fresh_compute_after_wake'] = sum(
        last_event(compute.get(row[8], empty).starts, row[11], row[12]) is not None
        for row in tail if row[7] is not None)
    last_epoll = [(at, row[10], row[11]) for row in tail
                  if (at := last_event(epoll[row[7]], row[10], row[11])) is not None]
    stats['trace_p99_band_epoll_exit'] = len(last_epoll)
    if last_epoll:
        stats['trace_p99_band_ready_to_epoll_exit_us'] = sum(a - r for a, r, _ in last_epoll) / len(last_epoll) / 1000
        stats['trace_p99_band_epoll_exit_to_wake_us'] = sum(w - a for a, _, w in last_epoll) / len(last_epoll) / 1000
    for name, events in (('epoll', epoll), ('futex', futex)):
        stats[f'trace_p99_band_{name}_exit_after_wake'] = sum(
            last_event(events[row[8]], row[11], row[12]) is not None for row in tail if row[7] is not None)
    stats['trace_p99_band_remote_polls'] = sum(row[7] is not None and row[7] != row[8] for row in tail)
    stats['trace_local_polls'] = sum(row[7] == row[8] for row in rows.values())
    stats['trace_matched_wakes'] = sum(row[7] is not None for row in rows.values())
    if summary:
        stats['trace_busiest_thread_cpu_us'] = max(info['cpu_us'] for info in summary.values())
        stats['trace_activations'] = sum(info['slices'] for info in summary.values())
    (path / 'summary.json').write_text(json.dumps(dict(stats, threads=summary,
        guest_idle_us={cpu: spans.between(first, last) / 1000 for cpu, spans in idle.items()}), indent=2) + '\n')
    return stats