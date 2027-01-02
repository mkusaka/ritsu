"""Fresh-connection placement and controls-only busy-tail identity pilots."""
import argparse
import bisect
from collections import Counter, defaultdict
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import re
import signal
import statistics
import subprocess
import tempfile
import time

import baseline as b
import protocells as p
from defaults import Failure
from quota_trace import Intervals, Trace, analyze, schedule
from replacement_judge import load_ok
from stage2_attribution import CounterWindow, FRESH, SUBJECT, Tail, order
from swap_checks import help_sample


@contextmanager
def settings(**env):
    before = {key: os.environ.get(key) for key in env}
    os.environ.update(env)
    try:
        yield
    finally:
        for key, value in before.items():
            if value is None:
                os.environ.pop(key)
            else:
                os.environ[key] = value


def task_names(pid):
    return {int(t.name): (t / 'comm').read_text().strip() for t in Path(f'/proc/{pid}/task').iterdir()}


def workers(pid):
    return sorted(tid for tid, name in task_names(pid).items()
                  if name == 'tokio-rt-worker' or re.fullmatch(r'ritsu(?:-proto)?-\d+', name))


def migrations(pid):
    result = {}
    for tid, name in task_names(pid).items():
        stat = Path(f'/proc/{pid}/task/{tid}/sched').read_text()
        value = re.search(r'^se\.nr_migrations\s*:\s*(\d+)', stat, re.M)
        result[tid] = (name, int(value[1]) if value else None)
    return result


class Pin:
    def __init__(self, cpus):
        self.cpus = cpus
        self.before = {}

    def __call__(self, stage, server):
        tasks = task_names(server.pid)
        if stage == 'ready':
            tids = workers(server.pid)
            if len(tids) != len(self.cpus) or set(tids) - tasks.keys():
                raise Failure(f'could not identify exactly two workers: {tasks}')
            for tid, cpu in zip(tids, self.cpus, strict=True):
                os.sched_setaffinity(tid, {cpu})
            self.before = {tid: sorted(os.sched_getaffinity(tid)) for tid in tasks}
        known = set(self.before)
        if (set(tasks) != known or any(os.sched_getaffinity(tid) != set(self.before[tid]) for tid in known)
                or any(self.before[tid] != [cpu] for tid, cpu in zip(workers(server.pid), self.cpus, strict=True))):
            raise Failure('worker pin or population changed')


def fresh_join(marks, events, first_id, expected):
    rows, waking, running = defaultdict(dict), defaultdict(list), defaultdict(list)
    for line in marks:
        kind, key, ns, tid, cpu = line.split()
        key = int(key)
        if key >= first_id:
            if kind in rows[key]:
                raise Failure('repeated connection phase')
            rows[key][kind] = (int(ns), int(tid), int(cpu))
    starts, ends = 0, 0
    for line in events:
        if line == 'start':
            starts += 1
        elif line == 'end':
            ends += 1
        elif line:
            kind, ns, tid, cpu = line.split()
            if kind not in ('D', 'R'):
                raise Failure(f'unknown fresh scheduler record: {kind}')
            (waking if kind == 'D' else running)[int(tid)].append((int(ns), int(cpu)))
    if starts != 1 or ends != 1 or set(rows) != set(range(first_id, first_id + expected)):
        raise Failure('incomplete accept/spawn/first-poll receipt')
    for times in (*waking.values(), *running.values()):
        times.sort()
    samples = []
    for key, stages in sorted(rows.items()):
        if set(stages) != {'A', 'S', 'P'}:
            raise Failure('missing marked phase')
        accept, spawn, poll = (stages[phase] for phase in 'ASP')
        if not accept[0] <= spawn[0] <= poll[0] or accept[1] != spawn[1]:
            raise Failure('misordered connection phases')
        wakes = waking[poll[1]]
        # The kernel record has already checked who initiated the wake (the acceptor).
        # A matching target and interval remain temporal evidence, not a queue or task ID.
        candidates = wakes[bisect.bisect_left(wakes, (spawn[0],)):bisect.bisect_right(wakes, (poll[0], 1 << 16))]
        wake, switch = None, None
        if len(candidates) == 1:
            wake = candidates[0]
            runs = running[poll[1]]
            at = bisect.bisect_left(runs, (wake[0],))
            if at < len(runs) and runs[at][0] <= poll[0]:
                switch = runs[at]
        samples.append(dict(id=key, accept=accept, spawn=spawn, poll=poll, acceptor_wake=wake, first_run=switch))
    return samples


class FreshTrace(Trace):
    def start_fresh(self, pid):
        tids = self.threads('before', pid)
        tids = ' || '.join(f'args.pid == {tid}' for tid in tids)
        cpus = ' || '.join(f'cpu == {cpu}' for cpu in self.server)
        source = self.path / 'kernel.bt'
        source.write_text(f'''
BEGIN {{ printf("start\\n"); }}
tracepoint:sched:sched_waking /{tids}/ {{
    if (tid == {pid}) {{ printf("D %llu %d %d\\n", nsecs(monotonic), args.pid, args.target_cpu); }}
}}
tracepoint:sched:sched_switch /{cpus}/ {{
    printf("R %llu %d %d\\n", nsecs(monotonic), args.next_pid, cpu);
}}
interval:s:5 {{ exit(); }}
END {{ printf("end\\n"); }}
''')
        self.launch(source)

    def __call__(self, stage, server):
        if stage == 'ready':
            self.start_fresh(server.pid)
        else:
            self.threads('after', server.pid)

    def result(self, expected):
        self.finish()
        before, after = (json.loads((self.path / f'{stage}-threads.json').read_text()) for stage in ('before', 'after'))
        if {k: v['allowed'] for k, v in before.items()} != {k: v['allowed'] for k, v in after.items()}:
            raise Failure('fresh trace thread population or affinity changed')
        rows = fresh_join((self.path / 'marks.tsv').read_text().splitlines(),
                          (self.path / 'kernel.txt').read_text().splitlines(), 16, expected)
        (self.path / 'joined.jsonl').write_text(''.join(json.dumps(row) + '\n' for row in rows))
        return dict(marked=len(rows), direct=sum(r['first_run'] is not None for r in rows),
                    same_cpu=sum(r['accept'][2] == r['poll'][2] for r in rows),
                    median_spawn_to_poll_ns=statistics.median(r['poll'][0] - r['spawn'][0] for r in rows))


def fresh(args):
    cpus = p.placement(False)
    server_cpus, client_cpu, width, spare = cpus
    if width != 2 or spare is None:
        raise Failure('fresh trial needs two physical server cores and two off-server CPU slots')
    server_ids = tuple(map(int, server_cpus.split(',')))
    (args.out / 'placement.json').write_text(json.dumps(cpus) + '\n')
    b.build_prototypes((b.CANDIDATE,))
    target = p.ROOT / 'perf/receive/target'
    target.mkdir(exist_ok=True)
    arms = ('present', 'candidate', 'tokio', 'awake', 'present-pin', 'candidate-pin', 'tokio-pin')
    with tempfile.TemporaryDirectory(dir=target) as tmp, (args.out / 'fresh.jsonl').open('w') as out:
        built = p.build(p.revision(SUBJECT), SUBJECT, target, Path(tmp), False, prototype=True)
        for arm, binary in built.items():
            with binary.open('rb') as f:
                print(json.dumps(dict(binary=arm, sha256=hashlib.file_digest(f, 'sha256').hexdigest())), file=out, flush=True)
        for variant in ('candidate', 'awake'):
            env = {'RITSU_FRESH_AWAKE_TRIAL': '1'} if variant == 'awake' else {}
            with settings(**env):
                held = help_sample(b.program('probe', b.CANDIDATE), None, server_ids, 2, 200,
                                   args.out / f'held-{variant}.log')
            print(json.dumps(dict(variant=variant, held=held)), file=out, flush=True)
            if held['lost'] or held['held_p99_us'] > 3000:
                raise Failure(f'{variant} failed the 3 ms blocked-turn probe')
        for protocol in FRESH:
            guarded = os.environ.get('RITSU_FRESH_PACER_GUARD') == '1'
            if guarded:
                calibrated = True
                for arm, copy in order(('present', 'tokio'), args.host):
                    row = p.sample(built, arm, protocol, 'fresh', 'paced', cpus, False, 2)
                    print(json.dumps(dict(protocol=protocol, variant=arm, copy=copy, mode='calibration', **row)),
                          file=out, flush=True)
                    calibrated &= bool(row['valid'])
                if not calibrated:
                    continue
            for mode in ('timing', 'pmu', 'trace'):
                if mode == 'trace' and protocol != 'h1':
                    continue
                variants = tuple(a for a in arms if mode != 'trace' or not a.endswith('-pin'))
                for variant, copy in order(variants, args.host):
                    arm = 'candidate' if variant == 'awake' else variant.removesuffix('-pin')
                    name = f'{mode}-{protocol}-{variant}-{copy}'
                    pin = Pin(server_ids) if variant.endswith('-pin') else None
                    pmu = CounterWindow('pmu', args.out / name, spare) if mode == 'pmu' else None
                    trace = FreshTrace(args.out / name, server_ids, [int(client_cpu)], int(spare)) if mode == 'trace' else None
                    env = {}
                    if trace:
                        env['RITSU_FRESH_MARKS'] = str(trace.path / 'marks.tsv')
                    if variant == 'awake':
                        env['RITSU_FRESH_AWAKE_TRIAL'] = '1'

                    threads = []

                    def observe(stage, proc):
                        for tool in (pin, pmu, trace):
                            if tool:
                                tool(stage, proc)
                        threads.append(migrations(proc.pid))

                    row = {}
                    try:
                        with settings(**env):
                            row = p.sample(built, arm, protocol, 'fresh', 'paced', cpus, False, 2, observe=observe)
                        before, after = threads
                        if before.keys() != after.keys():
                            raise Failure('thread population changed in the fresh window')
                        row['threads'] = {tid: dict(name=name, migrations=count - before[tid][1]
                                                   if count is not None and before[tid][1] is not None else None)
                                          for tid, (name, count) in after.items()}
                        if pmu:
                            row.update(pmu.result())
                        if trace:
                            row.update(trace.result(row['requests']))
                        if pin:
                            row['affinity'] = pin.before
                    except Failure as error:
                        if mode == 'timing':
                            raise
                        row['tool_failure'] = str(error)
                    finally:
                        if pmu:
                            pmu.close()
                        if trace and trace.process and trace.process.poll() is None:
                            trace.finish()
                    print(json.dumps(dict(protocol=protocol, variant=variant, copy=copy, mode=mode, **row)), file=out, flush=True)


class NamedTail(Tail):
    end_action = 'clear(@named);'

    def extra_probes(self, tids):
        self.identities = {}
        cpus = ' || '.join(f'cpu == {cpu}' for cpu in self.server)
        return f'''
tracepoint:sched:sched_switch /({cpus}) && args.prev_pid > 0 && !@named[args.prev_pid]/ {{
    @named[args.prev_pid] = 1;
    printf("N %d %d %d %s\\n", args.prev_pid, pid, cpu, comm);
}}
'''

    def task_identity(self, tid, group, cpu, name):
        self.identities[int(tid)] = (int(group), name)

    def start(self, pid, port):
        self.server_pid = pid
        self.controller = os.getpid()
        self.roles = {pid: 'server', self.client_pid: 'client', self.controller: 'controller'}
        super().start(pid, port)
        self.roles[self.process.pid] = 'trace-launcher'

    def report(self, rows, client, computes, switches, wakes, epoll, threads):
        super().report(rows, client, computes, switches, wakes, epoll, threads)
        _, waiting, _, _ = schedule(switches, wakes, set(map(int, threads)))
        totals = Counter()
        for line in (self.path / 'tail.jsonl').read_text().splitlines():
            row = json.loads(line)
            wait = waiting.get(row['waker'], Intervals([]))
            a, z = row['ready'], row['wake']
            for cpu, timeline in switches.items():
                at = max(0, bisect.bisect_right(timeline, (a, 1 << 32)) - 1)
                for (start, _, tid, _), (end, _, _, _) in zip(timeline[at:], timeline[at + 1:]):
                    if start >= z:
                        break
                    span = wait.between(max(a, start), min(z, end))
                    if span:
                        totals[cpu, tid] += span
        data = []
        for (cpu, tid), ns in totals.most_common():
            group, name = self.identities.get(tid, (None, 'unidentified'))
            try:
                leader = Path(f'/proc/{group}/comm').read_text().strip()
            except OSError:
                leader = None
            data.append(dict(cpu=cpu, tid=tid, tgid=group, name=name, leader=leader, ns=ns,
                             role='idle' if not tid else self.roles.get(group, 'other')))
        (self.path / 'occupants.json').write_text(json.dumps(data, indent=2) + '\n')


def tail_controls(args):
    cpus = b.processors()
    if len(cpus[0]) != 2 or len(cpus[1]) != 2 or b.physical_cpus(cpus[0]) & b.physical_cpus(cpus[1]):
        raise Failure('tail audit requires physically disjoint server and client sets')
    (args.out / 'placement.json').write_text(json.dumps(cpus) + '\n')
    cargo = ('cargo', f'+{b.RUST}', 'build', '--locked', '--release', '--bin', 'server', '--bin', 'multicore_client')
    b.run(*cargo, cwd=b.HOME)
    b.run(*cargo, '--features', 'quota-trace', '--target-dir', b.TRACE_BUILD, cwd=b.HOME)
    arms = ('ritsu', 'tokio')
    if args.mode == 'tail-identity':
        arms += (b.CANDIDATE,)
        b.build_prototypes(arms)
        b.build_prototypes(arms, counters=True, trace=True)
    b.PACED_WINDOW = 2000
    case = b.TAILS[0]
    assert case[0] == 'tail-busy'
    previous = os.sched_getaffinity(0)
    with (args.out / 'tail-controls.jsonl').open('w') as out:
        for controller_pin in (False, True):
            if controller_pin:
                os.sched_setaffinity(0, {cpus[1][1]})
            try:
                for arm, copy in order(arms, args.host):
                    name = f'{arm}-{copy}-{int(controller_pin)}'
                    control = b.socket_sample(case, arm, (cpus[0], cpus[1][:1]))
                    trace = NamedTail(args.out / name, cpus[0], cpus[1][:1], cpus[1][1])
                    row = {}
                    try:
                        row = b.socket_sample(case, arm, (cpus[0], cpus[1][:1]), trace=trace)
                        row.update(analyze(trace.path, row['latency_samples'], cpus=cpus[0], diagnostic=trace))
                        ratio = row['p999_us'] / control['p999_us']
                        row.update(trace_ratio=ratio, comparable=.85 <= ratio <= 1.15 and all(
                            load_ok(dict(r, isolated=True), spinning=True) for r in (row, control)))
                    except Failure as error:
                        if not any(word in str(error) for word in ('trace', 'join', 'sched_switch')):
                            raise
                        row['tool_failure'] = str(error)
                    print(json.dumps(dict(arm=arm, copy=copy, controller_pin=controller_pin, control=control, **row)),
                          file=out, flush=True)
            finally:
                os.sched_setaffinity(0, previous)


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('mode', choices=('fresh', 'tail-controls', 'tail-identity'))
    cli.add_argument('--host', type=int, required=True)
    cli.add_argument('--out', type=Path, required=True)
    args = cli.parse_args()
    args.out = args.out.resolve()
    args.out.mkdir(exist_ok=True)
    signal.signal(signal.SIGALRM, p.timeout)
    signal.alarm(46 * 60)
    (fresh if args.mode == 'fresh' else tail_controls)(args)


if __name__ == '__main__':
    main()
