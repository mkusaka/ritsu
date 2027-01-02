"""Separate native, PMU, scheduler and self-profile windows on the same five hosts."""
import argparse
from contextlib import contextmanager, ExitStack
import gzip
import json
import os
from pathlib import Path
import re
import select
import shutil
import signal
import subprocess
import sys
from tempfile import TemporaryDirectory
import time

import baseline as b
from defaults import Child, Failure
from help_cost import cut
from replacement_judge import small_load_ok
from swap_checks import help_sample, quota_command

BASE = '417b11f36258577807bda4c9fc36066caa9f309c6e222d37b00e9f387183115c'
TOOLS = '30b2aa37d1d1776b641a8b8a9cdde2306bffaa10945f148cbef33db2d8ce9211'
ARMS = {'present': ('stock', 'ritsu', 2), 'moving': ('moving', 'proto', 2),
        'tokio': ('stock', 'tokio', 2), 'one': ('moving', 'proto', 1), 'pin': ('pin', 'proto', 2)}
EVENTS = {'pmu': 'cycles:u,cycles:k,instructions:u,instructions:k', 'cache': 'r03:u,r03:k,r17:u,r17:k'}


def build(tree, check):
    archive = subprocess.check_output(['git', 'archive', BASE])
    subprocess.run(['tar', '-x', '-C', tree], input=archive, check=True)
    home = tree / 'perf/baseline'
    client = tree / 'perf/multicore/client.rs'
    shutil.copyfile('perf/multicore/client.rs', client)
    # Keep sockets open until after the observer has taken the end snapshot.
    cut(client, '    seen\n}', '    thread::sleep(Duration::from_millis(250));\n    seen\n}')
    b.RELEASE = home / 'target/release'
    for arm in ('stock', 'moving', 'pin'):
        if arm == 'pin':
            cut(tree / 'crates/ritsu-core-proto/src/runtime.rs', 'pub(crate) fn start_pinned<', 'pub fn start_pinned<')
            server = home / 'src/bin/server.rs'
            cut(server, 'runtime::{Spawner, Spread}', 'runtime::Spread')
            cut(server, 'let spawner = Spawner::current().unwrap();', '')
            cut(server, 'spawner.spawn(echo(socket, payload))', 'ritsu_core_proto::runtime::start_pinned(echo(socket, payload))')
            cut(home / 'src/bin/probe.rs', 'Spawner::current().unwrap().spawn(job)', 'ritsu_core_proto::runtime::start_pinned(job)')
        options = ['--bin', 'multicore_client'] if arm == 'stock' else ['--features', 'proto-candidate']
        b.run('cargo', '+' + b.RUST, 'check' if check else 'build', '--release', '--locked', '--bin', 'server',
              '--bin', 'probe', *options, cwd=home)
        if not check:
            for name in ('server', 'probe'):
                shutil.copy2(b.RELEASE / name, tree / f'{name}-{arm}')


def snapshot(pid, group):
    if (group / 'cgroup.procs').read_text().split() != [str(pid)]:
        raise Failure('expected the server alone in the CPU group')
    stats = dict(line.split() for line in (group / 'cpu.stat').read_text().splitlines())
    values = {k: int(stats[k]) for k in ('usage_usec', 'user_usec', 'system_usec')}
    ns = voluntary = involuntary = migrations = 0
    for task in Path(f'/proc/{pid}/task').iterdir():
        ran = int((task / 'schedstat').read_text().split()[0])
        ns += ran
        if task.name == str(pid):
            values['caller_ns'] = ran
        v, i = re.findall(r'^(?:non)?voluntary_ctxt_switches:\s+(\d+)', (task / 'status').read_text(), re.M)
        voluntary += int(v)
        involuntary += int(i)
        move = re.search(r'se.nr_migrations\s+:\s+(\d+)', (task / 'sched').read_text())
        if move:
            migrations += int(move[1])
        else:
            values['no_migration_counter'] = 1
    return dict(values, ns=ns, voluntary=voluntary, involuntary=involuntary, migrations=migrations)


def probes(pid):
    tids = [int(t.name) for t in Path(f'/proc/{pid}/task').iterdir()]
    def known(field):
        return ' || '.join(f'args->{field} == {tid}' for tid in tids)
    # ARM64 write/writev/sendto/sendmsg: store fd only, never buffers or pointers.
    return f'''BEGIN {{ printf("start\\n"); }}
tracepoint:sched:sched_switch /pid == {pid} || {known('next_pid')}/ {{
    printf("S %llu %d %d %lld %d\\n", nsecs, args->prev_pid, args->next_pid, args->prev_state, cpu);
}}
tracepoint:sched:sched_wakeup /{known('pid')}/ {{ printf("W %llu %d\\n", nsecs, args->pid); }}
tracepoint:raw_syscalls:sys_enter /pid == {pid}/ {{
    $id = args->id;
    $fd = ($id == 64 || $id == 66 || $id == 206 || $id == 211) ? args->args[0] : 0;
    printf("C %llu %d %lld %llu %d\\n", nsecs, tid, $id, $fd, cpu);
}}
tracepoint:raw_syscalls:sys_exit /pid == {pid}/ {{
    printf("R %llu %d %lld %lld\\n", nsecs, tid, args->id, args->ret);
}}
tracepoint:syscalls:sys_enter_exit_group /pid == {pid}/ {{ exit(); }}
interval:s:15 {{ exit(); }}
END {{ printf("end\\n"); }}
'''


@contextmanager
def trace(pid, path, tracer):
    source = path.with_suffix('.bt')
    source.write_text(probes(pid))
    with path.open('w') as out, path.with_suffix('.err').open('w') as err:
        proc = subprocess.Popen(['sudo', '-n', 'taskset', '-c', str(tracer), 'env', 'BPFTRACE_PERF_RB_PAGES=256',
                                 'bpftrace', '-q', '-B', 'line', source], stdout=out, stderr=err)
        with path.open() as stream:
            deadline = time.monotonic() + 12
            while stream.readline() != 'start\n':
                if proc.poll() is not None or time.monotonic() > deadline:
                    raise Failure('scheduler trace did not start')
                time.sleep(.02)
        yield
        if proc.wait(timeout=18) or re.search(r'lost|dropped', path.with_suffix('.err').read_text(), re.I):
            raise Failure('incomplete trace')
    compress(path)


def compress(path):
    with path.open('rb') as src, gzip.open(str(path) + '.gz', 'wb', compresslevel=2) as dst:
        shutil.copyfileobj(src, dst)
    path.unlink()


@contextmanager
def perf(pid, tool, path):
    data = path.with_suffix('.data')
    if tool == 'profile':
        opts = ['record', '-q', '-e', 'cycles', '-c', '40009', '-o', data]
    else:
        opts = ['stat', '-x,', '--no-big-num', '-e', EVENTS[tool], '-o', path]
    read, send = os.pipe()
    ack, write = os.pipe()
    with path.with_suffix('.err').open('w') as err, os.fdopen(send, 'wb', 0) as commands, os.fdopen(ack, 'rb', 0) as reply:
        proc = subprocess.Popen(['perf', *opts, '-p', str(pid), '--delay=-1', f'--control=fd:{read},{write}'],
                                pass_fds=(read, write), stderr=err)
        os.close(read)
        os.close(write)
        def control(command):
            commands.write(command + b'\n')
            if not select.select([reply], [], [], 8)[0] or reply.read(64).strip(b'\0\n') != b'ack':
                raise Failure('missing perf acknowledgement')
        try:
            yield control
        finally:
            if proc.poll() is None:
                proc.send_signal(signal.SIGINT)
            status = proc.wait(timeout=20)
        if status not in (0, -signal.SIGINT):
            raise Failure(f'perf exited {status}')
        if tool == 'profile':
            with path.open('w') as text:
                subprocess.run(['perf', 'script', '--no-inline', '--show-lost-events', '-i', data, '-F',
                                'comm,pid,tid,misc,time,period,event,ip,sym,dso'], stdout=text, stderr=err, check=True)
            compress(path)
            data.unlink()


def window(tree, cpus, group, arm, conns, tool, path, *, arms=ARMS):
    binary, runtime, workers = arms[arm]
    ms = 10000 if tool == 'time' else 6000
    cmd = [tree / f'server-{binary}', runtime, workers, b.SMALL, 'plain']
    server = Child(cpus[0], *quota_command(cmd, group))
    pid = server.process.pid
    with ExitStack() as stack:
        stack.callback(server.close)
        address, _ = server.expect('listening')
        client = b.load_client(cpus[1], address[0], conns, b.SMALL, '=burst-5000', ms)
        stack.callback(client.close)
        client.expect('connected')
        server.send('noise')
        tids = sorted(int(t.name) for t in Path(f'/proc/{pid}/task').iterdir())
        if tool == 'trace':
            stack.enter_context(trace(pid, path, cpus[1][-1]))
        controlled = tool in EVENTS or tool == 'profile'
        if controlled:
            control = stack.enter_context(perf(pid, tool, path))
        client.send('go')
        client.expect('begin')
        start = time.monotonic_ns()
        before = snapshot(pid, group)
        if controlled:
            control(b'enable')
        client.expect('end')
        if controlled:
            control(b'disable')
        after = snapshot(pid, group)
        end = time.monotonic_ns()
        _, lines = client.expect('done')
        server.send('quit')
        if server.process.wait(timeout=5):
            raise Failure('bad server exit')
    v = {line[0]: line[1:] for line in lines}
    n = int(v['replies'][0])
    row = dict(replies=n, per_second=n * 1000 / ms, sent=int(v['arrivals'][0]), near=float(v['arrivals'][1]),
               latency_samples=int(v['latency'][0]), p99_us=float(v['latency'][2]), max_us=float(v['latency'][4]),
               client_lag_us=float(v['lag'][3]), isolated=True, pid=pid, tids=tids, start=start, end=end)
    row.update({k: after[k] - before[k] for k in before})
    if 'no_migration_counter' in row:
        row['migrations'] = None
    row['valid'] = n == row['sent'] == row['latency_samples'] == ms * 5 and small_load_ok(row, True)
    return row


def run(tree, out, group, host):
    cpus = b.processors()
    assert len(b.physical_cpus(cpus[0])) == 2 and len(cpus[1]) == 2
    assert b.physical_cpus(cpus[0]).isdisjoint(b.physical_cpus(cpus[1]))
    os.environ.update(PROTO_CANDIDATE_LAYOUT='shared', LC_ALL='C')
    cpu = Path('/sys/devices/system/cpu')
    states = {str(p): p.read_text().strip() for i in cpus[0] for key in ('cpufreq/scaling_cur_freq', 'cpuidle/state*/name')
              for p in (cpu / f'cpu{i}').glob(key)}
    (out / 'receipt.json').write_text(json.dumps(dict(host=host, cpus=cpus, states=states, base=BASE, tools=TOOLS)))
    shutil.copyfile('/usr/include/asm-generic/unistd.h', out / 'unistd.h')
    arms = list(ARMS)
    with (out / 'samples.jsonl').open('w', buffering=1) as log:
        for tool in ('time', 'pmu', 'trace', 'cache', 'profile'):
            for n in range(10 if tool == 'time' else 2):
                order = arms if n % 2 == 0 else arms[::-1]
                first = (host + n // 2) % len(order)
                for conns in ((64, 1000) if n % 2 == 0 else (1000, 64)):
                    for arm in order[first:] + order[:first]:
                        path = out / f'{tool}-{conns}-{arm}-{n}.txt'
                        try:
                            row = window(tree, cpus, group, arm, conns, tool, path)
                        except (Failure, OSError, subprocess.SubprocessError) as error:
                            print(path.name, error, flush=True)
                            row = dict(valid=False, failure=str(error))
                        log.write(json.dumps(dict(tool=tool, conns=conns, arm=arm, n=n, **row)) + '\n')
                print(tool, n, flush=True)
        for arm in ('moving', 'pin'):
            cmd = [tree / f'probe-{arm}', 'proto']
            plant = ['env', 'PROTO_WATCH_US=0', *cmd] if arm == 'moving' else None
            result = help_sample(cmd, plant, cpus[0], 2, b.HELP_BLOCKS, out / f'help-{arm}.txt')
            log.write(json.dumps(dict(tool='help', arm=arm, **result)) + '\n')
    # Inspect the original moving bodies, not the visibility edit in the pin archive.
    files = ['scripts/ir-debug.py', 'crates/ritsu-core-proto/src/runtime.rs', 'perf/baseline/src/bin/server.rs']
    for name in files:
        (tree / name).write_bytes(subprocess.check_output(['git', 'show', (TOOLS if name.startswith('scripts') else BASE) + ':' + name]))
    (tree / files[0]).chmod(0o755)  # Cargo invokes the wrapper through a symlink.
    with (out / 'ir.json').open('w') as ir:
        subprocess.run([sys.executable, files[0], '--json', '--toolchain', b.RUST, '--manifest-path', 'perf/baseline/Cargo.toml',
                        '--bin', 'server', '--features', 'proto-candidate', 'ritsu-core-proto::runtime::Shared::steal',
                        files[1] + ':1058-1092', files[1] + ':1160-1173'], cwd=tree, stdout=ir, check=False)
    rows = [json.loads(line) for line in (out / 'samples.jsonl').read_text().splitlines()]
    for conns in (64, 1000):
        for tool in ('time', 'pmu', 'trace', 'cache', 'profile'):
            valid = [r for r in rows if r['tool'] == tool and r['conns'] == conns and r['valid']]
            common = set.intersection(*({r['n'] for r in valid if r['arm'] == a} for a in arms))
            if len(common) < (8 if tool == 'time' else 1):
                raise Failure(f'not enough common {conns} {tool} windows')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--host', type=int, choices=range(1, 6))
    parser.add_argument('--group', type=Path)
    parser.add_argument('--out', type=Path)
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    if not args.check and not (args.host and args.group and args.out and b.ARM and b.LINUX and os.getenv('GITHUB_ACTIONS') == 'true'):
        parser.error('requires free hosted ARM64 Linux')
    with TemporaryDirectory(dir='.') as tmp:
        tree = Path(tmp).resolve()
        build(tree, args.check)
        if not args.check:
            run(tree, args.out, args.group, args.host)
