"""One-CPU diagnostic: join TCP readiness, read wake/poll and Linux scheduling by request."""
import bisect
from collections import Counter, defaultdict
import json
import math
from pathlib import Path
import re
import struct
import subprocess
import time

from defaults import Failure

RECORD = struct.Struct('<QQIHBx')  # monotonic ns, sequence, TID, peer port, kind


def probes(cpu, port, tids):
    def known(field):
        return ' || '.join(f'{field} == {tid}' for tid in tids)

    return f'''
BEGIN {{ printf("start\\n"); }}
tracepoint:sched:sched_switch /cpu == {cpu}/ {{
    printf("S %llu %d %d %lld\\n", nsecs(monotonic), args.prev_pid, args.next_pid, args.prev_state);
}}
tracepoint:sched:sched_wakeup /{known('args.pid')}/ {{
    printf("A %llu %d\\n", nsecs(monotonic), args.pid);
}}
tracepoint:syscalls:sys_exit_epoll_pwait* /{known('tid')}/ {{
    printf("I %llu %d %ld\\n", nsecs(monotonic), tid, args.ret);
}}
tracepoint:syscalls:sys_enter_sched_yield /{known('tid')}/ {{
    printf("Y %llu %d\\n", nsecs(monotonic), tid);
}}
kprobe:sock_def_readable /((struct sock *)arg0)->__sk_common.skc_num == {port}/ {{
    $remote = ((struct sock *)arg0)->__sk_common.skc_dport;
    printf("K %llu %u\\n", nsecs(monotonic), bswap($remote));
}}
interval:s:5 {{ exit(); }}
END {{ printf("end\\n"); }}
'''


class Trace:
    def __init__(self, path, server, client):
        if not server or not client or set(server) & set(client) or len(server + client) < 3:
            raise Failure('quota trace needs a separate CPU for the server, client and tracer')
        self.path = path.resolve()
        self.path.mkdir()
        self.cpu, self.tracer = server[0], (server[1:] + client[1:])[0]
        self.process = None

    def threads(self, stage, pid):
        result = {}
        for thread in Path(f'/proc/{pid}/task').iterdir():
            fields = (thread / 'status').read_text()
            result[int(thread.name)] = dict(
                name=(thread / 'comm').read_text().strip(),
                schedstat=list(map(int, (thread / 'schedstat').read_text().split())),
                switches=[int(value) for value in re.findall(r'\b(?:non)?voluntary_ctxt_switches:\s+(\d+)', fields)],
            )
        (self.path / f'{stage}-threads.json').write_text(json.dumps(result, indent=2) + '\n')
        return result

    def counts(self, stage, lines):
        (self.path / f'{stage}-counts.txt').write_text('\n'.join(' '.join(line) for line in lines) + '\n')

    def start(self, pid, port):
        tids = self.threads('before', pid)
        source = self.path / 'kernel.bt'
        source.write_text(probes(self.cpu, port, tids))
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
    """R and R+ (preempted, TASK_REPORT_MAX) remain runnable across switches."""
    running, waiting, unknown, off = defaultdict(list), defaultdict(list), defaultdict(list), {}
    at, previous, _, state = switches[0]
    off[previous] = at, state
    for (start, _, tid, _), (end, previous, _, state) in zip(switches, switches[1:]):
        if previous != tid or end <= start:
            raise Failure('discontinuous sched_switch trace on server CPU')
        if tid in tids and tid in off:
            departed, previous_state = off[tid]
            runnable = departed
            if previous_state not in (0, 256):
                at = bisect.bisect_left(wakes[tid], departed)
                if at == len(wakes[tid]) or wakes[tid][at] > start:
                    # This off-CPU interval has no measured split between asleep and runnable.
                    unknown[tid].append((departed, start))
                    runnable = start
                else:
                    runnable = wakes[tid][at]
                    if sleeps is not None:
                        sleeps.append((tid, departed, runnable, start))
            waiting[tid].append((runnable, start))
        off[tid] = end, state
        running[tid].append((start, end))
    return tuple({tid: Intervals(spans) for tid, spans in states.items()}
                 for states in (running, waiting, unknown))


def percentile(values, fraction):
    return sorted(values)[math.ceil(fraction * len(values)) - 1]


def request_rows(path, ready, waiting, unknown, tids, lower, upper):
    events, client = defaultdict(list), {}
    for file in path.glob('server-*.bin'):
        for ns, seq, tid, port, kind in RECORD.iter_unpack(file.read_bytes()):
            events[port].append((ns, seq, tid, chr(kind)))
    for file in path.glob('client-*.tsv'):
        for line in file.read_text().splitlines():
            seq, end, latency = map(int, line.split())
            if seq in client:
                raise Failure('repeated client request identity')
            client[seq] = end, latency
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
                end, latency = client[seq]
                start = end - latency
                if lower <= start <= arrivals[at] <= ns <= end <= upper:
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
                                 latency - (p - r), waker, poller, r)
            polls, seen = [], []
    return rows, client, events[0]


def analyze(path, expected, *, replay=None):
    ready, wakes, waits, yields, switches = defaultdict(list), defaultdict(list), Counter(), Counter(), []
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
        if kind not in ('K', 'A', 'I', 'Y', 'S'):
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
        elif kind == 'Y':
            yields[key] += 1
        else:
            switches.append((ns, key, *rest))
    if len(switches) < 2:
        raise Failure('missing sched_switch events')
    for times in (*wakes.values(), *ready.values()):
        times.sort()
    switches.sort()
    threads = json.loads((path / 'before-threads.json').read_text())
    after = json.loads((path / 'after-threads.json').read_text())
    if threads.keys() != after.keys():
        raise Failure('server thread population changed during trace')
    tids = set(map(int, threads))
    sleeps = [] if replay is not None else None
    running, waiting, unknown = schedule(switches, wakes, tids, sleeps)
    rows, client, computes = request_rows(path, ready, waiting, unknown, tids, switches[0][0], switches[-1][0])
    if len(client) != expected or not client:
        raise Failure(f'client clock log contains {len(client)} of {expected} latency samples')
    ordered = sorted(client, key=lambda seq: client[seq][1])
    cohort = ordered[math.ceil(.99 * len(ordered)) - 1:math.ceil(.995 * len(ordered))]
    tail = [rows[seq] for seq in cohort if seq in rows]
    if len(rows) < .995 * expected or len(tail) < .99 * len(cohort):
        raise Failure(f'request joins {len(rows)}/{expected}, p99 band {len(tail)}/{len(cohort)}')
    first, last = min(end - d for end, d in client.values()), max(end for end, _ in client.values())
    if replay is not None:
        return replay(rows, computes, switches=switches, sleeps=sleeps, threads=threads,
                      returns=returns, first=first, last=last)
    summary = {}
    for text, info in threads.items():
        tid = int(text)
        use = running.get(tid, Intervals([]))
        spans = [end - start for start, end in zip(use.starts, use.ends) if first <= start <= end <= last]
        picks = sorted(mark for mark in computes if mark[2] == tid and first <= mark[0] <= last)
        spans_compute = [(a, b) for (a, _, _, kind), (b, _, _, next_kind) in zip(picks, picks[1:])
                         if kind == 'B' and next_kind == 'E']
        spent = sum(use.between(a, b) for a, b in spans_compute)
        summary[text] = dict(name=info['name'], cpu_us=use.between(first, last) / 1000,
                             slices=len(spans), slice_p50_us=percentile(spans, .5) / 1000 if spans else 0,
                             slice_p99_us=percentile(spans, .99) / 1000 if spans else 0,
                             polls=sum(r[8] == tid for r in rows.values()), wakes=sum(r[7] == tid for r in rows.values()),
                             compute_polls=len(spans_compute), compute_cpu_us=spent / 1000, os_yields=yields[tid],
                             unknown_off_cpu_intervals=len(unknown[tid].starts) if tid in unknown else 0,
                             epoll={k: waits[tid, k] for k in ('events', 'timeout', 'error')})
    names = ('end_to_end', 'cpu_before_wake', 'ready_to_wake_other', 'cpu_after_wake', 'wake_to_poll_other',
             'no_matching_wake_other', 'outside_ready_to_poll')
    parts = {f'trace_p99_band_{name}_us': sum(row[i] for row in tail) / len(tail) / 1000 for i, name in enumerate(names)}
    stats = dict(parts, trace_joined=len(rows), trace_p99_band_joined=len(tail),
                 trace_p99_band_no_wake=sum(row[7] is None for row in tail),
                 trace_matched_wakes=sum(row[7] is not None for row in rows.values()),
                 trace_local_polls=sum(row[7] == row[8] for row in rows.values()))
    (path / 'summary.json').write_text(json.dumps(dict(stats, threads=summary), indent=2) + '\n')
    return stats