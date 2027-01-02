"""Free-host diagnostic only. This output is not a replacement receipt."""
import argparse
from collections import Counter, defaultdict
import csv
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import re
import select
import signal
import subprocess
import tempfile
import time

import baseline as b
import protocells as p
from defaults import Failure
from h2_profile import summarize
from quota_trace import Intervals, Trace, analyze, schedule
from replacement_judge import load_ok

SUBJECT = 'b49c2505e3b73a00d25816e8ffacad0a710bc2443da721872b8570204b2458bf'
TAIL_ARMS = ('ritsu', b.CANDIDATE, 'tokio')
TOOLS = 'task-clock,cycles,instructions,context-switches,cpu-migrations'
FRESH = ('h1', 'h1-tls', 'ws', 'h2')
READ = ('read', 'readv', 'recvfrom', 'recvmsg')
WRITE = ('write', 'writev', 'sendto', 'sendmsg')
SOCKET_CALL = re.compile(r'^(\w+)\(\d+<TCP(?:v6)?:\[[^\]]+\]>.*\)\s+= (-?\d+)\b')
PHASES = (
    ('accept', r'\b(?:__\w+_)?accept4?\b|TcpListener::accept'),
    ('spawn', r'::(?:spawn|spawn_free|spawn_seated|new_task)\b|task::allocate\b'),
    ('registration', r'\bepoll_ctl\b|(?:source|reactor|registration)::.*::register\b|TcpStream::from_std\b'),
    ('read', r'\b(?:tcp_recvmsg|recvfrom|recvmsg)\b|::poll_read\b'),
    ('reply', r'\b(?:tcp_sendmsg|sendto|sendmsg)\b|::poll_write(?:_vectored)?\b'),
    ('close', r'\b(?:tcp_close|tcp_shutdown)\b|::poll_shutdown\b'),
    ('retirement', r'::(?:retire|unlist|unregister|clear_future)\b'),
)


def phase(frames):
    # The leaf wins. This labels a stack, not the first read or the last write of a connection.
    return next((name for symbol, _ in frames for name, pattern in PHASES if re.search(pattern, symbol)), 'unassigned')


def order(arms, slot):
    arms = [(arm, copy) for copy in ('A', 'B') for arm in arms]
    return arms[slot % len(arms):] + arms[:slot % len(arms)]


def stop(proc):
    if proc.poll() is None:
        proc.send_signal(signal.SIGINT)
    return proc.wait(timeout=10)


class CounterWindow:
    def __init__(self, kind, path, cpu):
        self.kind, self.path, self.cpu = kind, path, cpu
        self.proc = None
        self.heap = []
        self.control = None
        self.pid = None

    def __call__(self, stage, server):
        if self.kind == 'heap':
            print('allocations', file=server.stdin, flush=True)
            self.heap.append(tuple(map(int, server.stdout.readline().split(','))))
        elif stage == 'ready':
            cmd = ['taskset', '-c', self.cpu]
            if self.kind == 'syscalls':
                with self.path.with_suffix('.err').open('w') as err:
                    self.proc = subprocess.Popen([*cmd, 'strace', '-ff', '-qq', '-s', '0', '-yy',
                                                  '-e', 'trace=%network,read,readv,write,writev,close,epoll_ctl,futex',
                                                  '-o', self.path, '-p', str(server.pid)], stderr=err)
                tasks = list(Path(f'/proc/{server.pid}/task').glob('*/status'))
                for _ in range(200):
                    if tasks and all(f'TracerPid:\t{self.proc.pid}\n' in t.read_text() for t in tasks):
                        return
                    if self.proc.poll() is not None:
                        break
                    time.sleep(.01)
                raise Failure('strace did not attach to the server threads')
            self.pid = server.pid
            if self.kind == 'profile':
                tool = ['record', '-e', 'cpu-clock', '-c', '100000', '--call-graph', 'dwarf,8192', '-m', '128']
            else:
                tool = ['stat', '--no-big-num', '-x,', '-e', TOOLS]
            send, ack = os.pipe(), os.pipe()
            try:
                with self.path.with_suffix('.err').open('w') as err:
                    self.proc = subprocess.Popen([*cmd, 'perf', *tool, '-D', '-1',
                                                  f'--control=fd:{send[0]},{ack[1]}',
                                                  '-o', self.path, '-p', str(self.pid)],
                                                 pass_fds=(send[0], ack[1]), stderr=err)
                self.control = (send[1], ack[0])
                self.perf_command(b'enable\n')
            finally:
                os.close(send[0])
                os.close(ack[1])
        elif self.proc is not None:
            if self.control:
                self.perf_command(b'disable\n')
            status = stop(self.proc)
            if status not in (0, -signal.SIGINT, 128 + signal.SIGINT):
                raise Failure(f'{self.kind} exit {status}')

    def perf_command(self, command):
        send, ack = self.control
        try:
            os.write(send, command)
        except BrokenPipeError as error:
            raise Failure('perf control channel closed') from error
        if not select.select([ack], [], [], 5)[0] or os.read(ack, 16).rstrip(b'\n\0') != b'ack':
            raise Failure(f'perf did not acknowledge {command.strip()!r}')

    def close(self):
        if self.control:
            for fd in self.control:
                os.close(fd)
        if self.proc and self.proc.poll() is None:
            stop(self.proc)

    def result(self):
        if self.kind == 'heap':
            names = ('allocations', 'deallocations', 'reallocations', 'allocated_bytes', 'deallocated_bytes')
            a, z = self.heap
            return dict(zip(names, (i - j for i, j in zip(z, a, strict=True)), strict=True))
        if self.kind == 'syscalls':
            result = socket_totals(line for file in self.path.parent.glob(self.path.name + '.[0-9]*')
                                   for line in file.read_text().splitlines())
            if not result['socket_read_bytes'] or not result['socket_write_bytes']:
                raise Failure('no complete stream socket trace')
            return dict(result)
        if self.kind == 'profile':
            script = ['perf', 'script', '-i', self.path, '--show-lost-events', '-F', 'pid,ip,sym,dso']
            text = subprocess.check_output(script, text=True)
            flat = subprocess.check_output([*script, '--hide-call-graph'], text=True)
            self.path.with_suffix('.stacks').write_text(text)
            self.path.with_suffix('.ips').write_text(flat)
            groups, leaves = summarize(text, flat, self.pid, phase)
            return dict(samples=groups.total(), phases=dict(groups), leaves=dict(leaves.most_common(40)))
        return perf_totals(self.path.read_text())


def socket_totals(lines):
    totals = Counter(dict(socket_read_calls=0, socket_write_calls=0, socket_read_bytes=0, socket_write_bytes=0))
    for line in lines:
        match = SOCKET_CALL.match(line)
        if match:
            call, result = match.groups()
            if call in (*READ, *WRITE):
                direction = 'read' if call in READ else 'write'
                totals[f'socket_{direction}_calls'] += 1
                totals[f'socket_{direction}_bytes'] += max(int(result), 0)
                totals[f'{call}_calls'] += 1
                totals[f'{call}_errors'] += int(result) < 0
                totals[f'{call}_bytes'] += max(int(result), 0)
        if '(' in line and (name := line.split('(', 1)[0]).isidentifier():
            totals[f'sys_{name}'] += 1
    return totals


def perf_totals(text):
    result = dict.fromkeys(TOOLS.split(','))
    for fields in csv.reader(text.splitlines()):
        if len(fields) >= 5:
            value, _, name, _, share = fields[:5]
            if name in result and not value.startswith('<') and share and float(share.rstrip('%')) >= 99:
                result[name] = float(value)
    return result


class Tail(Trace):
    def report(self, rows, client, computes, switches, wakes, epoll, threads):
        ordered = sorted(client, key=lambda seq: client[seq][1], reverse=True)
        cohort = ordered[:math.ceil(.001 * len(ordered))]
        if sum(seq in rows for seq in cohort) < .99 * len(cohort):
            raise Failure('incomplete slowest 0.1% join')
        running, _, _, _ = schedule(switches, wakes, set(map(int, threads)))
        spans = defaultdict(list)
        for tid in running:
            points = [(ns, kind) for ns, _, worker, kind in sorted(computes) if worker == tid]
            spans[tid] = [(a, z) for (a, start), (z, end) in zip(points, points[1:]) if start == 'B' and end == 'E']
        with (self.path / 'tail.jsonl').open('w') as out:
            for seq in cohort:
                if seq not in rows:
                    continue
                (total, before, dispatch, after, queue, no_wake, other, waker, worker, lag, ready, wake, poll,
                 to_readiness, to_frame, to_reply) = rows[seq]

                def compute(tid, a, z):
                    return sum(running[tid].between(max(a, i), min(z, j))
                               for i, j in spans[tid] if i < z and a < j) if tid in running else 0

                last = max((tick for tick in epoll[waker] if ready <= tick <= wake), default=None)
                print(json.dumps(dict(seq=seq, total=total, launch=lag, ready_to_wake=dispatch,
                                      wake_to_poll=queue, waker_runnable_off_cpu=before,
                                      worker_runnable_off_cpu=after, no_wake=no_wake, other=other,
                                      waker=waker, worker=worker, waker_compute=compute(waker, ready, wake),
                                      worker_compute=compute(worker, wake, poll), ready=ready, wake=wake, poll=poll,
                                      to_readiness=to_readiness, poll_to_frame=to_frame, frame_to_reply=to_reply,
                                      epoll_exit_on_waker=last)), file=out)


def tail(args):
    cpus = b.processors()
    if len(cpus[0]) != 2 or len(cpus[1]) != 2 or b.physical_cpus(cpus[0]) & b.physical_cpus(cpus[1]):
        raise Failure('need separate server and client CPU sets')
    (args.out / 'placement.json').write_text(json.dumps(cpus) + '\n')
    cargo = ('cargo', f'+{b.RUST}', 'build', '--locked', '--release')
    server = ('--bin', 'server', '--bin', 'multicore_client')
    b.run(*cargo, *server, cwd=b.HOME)
    b.build_prototypes(TAIL_ARMS)
    b.run(*cargo, *server, '--features', 'quota-trace', '--target-dir', b.TRACE_BUILD, cwd=b.HOME)
    b.build_prototypes(TAIL_ARMS, counters=True, trace=True)
    case = b.TAILS[0]
    if case[0] != 'tail-busy':
        raise Failure('tail workload changed')
    with (args.out / 'tail-samples.jsonl').open('w') as file:
        for traced in (False, True):
            b.PACED_WINDOW = 2000 if traced else 10000
            for n in range(3 if traced else 5):
                for arm, copy in order(TAIL_ARMS, args.host + n):
                    label = f'{arm}-{copy}-{n}'
                    path = args.out / label
                    if traced:
                        control = b.socket_sample(case, arm, (cpus[0], cpus[1][:1]))
                        tracer = Tail(path, cpus[0], cpus[1][:1], cpus[1][1])
                    else:
                        control, tracer = None, None
                    try:
                        row = b.socket_sample(case, arm, (cpus[0], cpus[1][:1]), trace=tracer)
                        # Throughput counts replies inside the window; the latency cohort drains past it.
                        row.update(isolated=True)
                        row['valid'] = load_ok(row, spinning=True, tail=not traced)
                        if traced:
                            ratio = row['p999_us'] / control['p999_us']
                            row.update(trace_ratio=ratio, comparable=.85 <= ratio <= 1.15,
                                       **analyze(path, row['latency_samples'], cpus=cpus[0], diagnostic=tracer))
                            if any(before['allowed'] != after['allowed'] for before, after in zip(
                                    json.loads((path / 'before-threads.json').read_text()).values(),
                                    json.loads((path / 'after-threads.json').read_text()).values(), strict=True)):
                                raise Failure('server affinity changed')
                    except Failure as error:
                        if not traced or 'trace' not in str(error) and 'join' not in str(error):
                            raise
                        row = dict(failure=str(error))
                    print(json.dumps(dict(arm=arm, copy=copy, round=n, traced=traced, control=control, **row)),
                          file=file, flush=True)


def protocols(args):
    cpus = p.placement(False)
    arm64 = platform.machine() == 'aarch64'
    if not cpus[3] or (arm64 and cpus[2] != 2):
        raise Failure('protocol diagnostics need a spare CPU and two server cores on ARM64')
    (args.out / 'protocol-placement.json').write_text(json.dumps(cpus) + '\n')
    uploads = ('h1', 'h1-tls', 'ws') if arm64 else ('h1-tls',)
    targets = [(proto, 'upload', 'closed', kind) for proto in uploads for kind in ('native', 'syscalls')]
    if arm64:
        targets += [(proto, 'fresh', 'paced', kind) for proto in FRESH
                    for kind in ('native', 'one-worker', 'reuse', 'pmu', 'heap', 'profile', 'syscalls')]
    target = p.ROOT / 'perf/receive/target'
    target.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=target) as tmp, (args.out / 'protocols.jsonl').open('w') as file:
        for census in (False, True) if arm64 else (False,):
            dest = Path(tmp) / ('heap' if census else 'native')
            dest.mkdir()
            # Line tables keep optimized stacks useful without changing source or runtime options.
            os.environ['CARGO_PROFILE_RELEASE_DEBUG'] = '1'
            built = p.build(p.revision(SUBJECT), SUBJECT, target, dest, False, census=census, prototype=True)
            for arm, path in built.items():
                with path.open('rb') as binary:
                    digest = hashlib.file_digest(binary, 'sha256').hexdigest()
                print(json.dumps(dict(binary=arm, census=census, sha256=digest)), file=file, flush=True)
            for proto, cell, load, kind in targets:
                if (kind == 'heap') != census:
                    continue
                for arm, copy in order(p.ARMS, args.host):
                    name = f'{proto}-{cell}-{kind}-{arm}-{copy}'
                    raw = args.out / name
                    place = (*cpus[:2], 1, cpus[3]) if kind == 'one-worker' else cpus
                    window = CounterWindow(kind, raw, cpus[3]) if kind in ('syscalls', 'pmu', 'heap', 'profile') else None
                    try:
                        row = p.sample(built, arm, proto, cell, load, place, False,
                                       2 if cell == 'fresh' else 1, reuse=kind == 'reuse', observe=window)
                        if window:
                            try:
                                values = window.result()
                                if kind == 'syscalls':
                                    up, down, _ = p.CELLS[cell]
                                    if (values['socket_read_bytes'] < row['requests'] * up
                                            or values['socket_write_bytes'] < row['requests'] * down):
                                        raise Failure('traced TCP bytes did not cover checked payloads')
                                row.update(values)
                            except (Failure, ValueError, subprocess.SubprocessError) as error:
                                row['tool_failure'] = str(error)
                    except Failure as error:
                        row = dict(tool_failure=str(error))
                    finally:
                        if window:
                            window.close()
                    print(json.dumps(dict(protocol=proto, cell=cell, kind=kind, arm=arm, copy=copy, **row)),
                          file=file, flush=True)


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('mode', choices=('tail', 'protocols'))
    cli.add_argument('--host', type=int, required=True)
    cli.add_argument('--out', type=Path, required=True)
    args = cli.parse_args()
    if p.git(p.ROOT, 'diff', '--name-only', SUBJECT, 'HEAD', '--', 'crates'):
        cli.error('product code differs from the immutable subject')
    args.out = args.out.resolve()
    args.out.mkdir(exist_ok=True)
    signal.signal(signal.SIGALRM, p.timeout)
    signal.alarm(35 * 60)
    (tail if args.mode == 'tail' else protocols)(args)


if __name__ == '__main__':
    main()
