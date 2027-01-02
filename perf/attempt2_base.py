"""Free three-host diagnostics for attempt 2's base, not an acceptance screen."""
import argparse
import csv
import json
import os
from pathlib import Path
import resource
import shutil
import subprocess
import tempfile

import attempt2_http
import baseline as b
from replacement_judge import small_load_ok
from replacement_pilot import CELLS, STOCK, WINDOW, count_sample
from swap_checks import help_sample, idle

ARMS = ('ritsu', 'tokio', 'before', 'after')
BASE = '8e048a9627cda9a6fe03d3b1c1785f403c721da64eae2ecac19c948fdb07264e'


def built_pair(scratch, *, with_counts=True, alarm_screen=False):
    def build(arm):
        for counter in (False, True) if with_counts and arm != 'ring' else (False,):
            b.build_prototypes((b.CANDIDATE,), counters=counter)
            root = b.built(b.CANDIDATE, counter) / 'release'
            if counter:
                shutil.copy2(root / 'server', scratch / f'{arm}-counters')
            else:
                for exe in ('server', 'probe'):
                    shutil.copy2(root / exe, scratch / f'{arm}-{exe}')

    build('after')
    src = 'crates/ritsu-core-proto/src'
    if alarm_screen:
        paths = [Path(src) / name for name in ('driver.rs', 'runtime.rs', 'task.rs', 'timers.rs')]
        paths.append(Path(src).parent / 'Cargo.toml')
        saved = [path.read_bytes() for path in paths]
        try:
            for path in paths:
                path.write_bytes(subprocess.check_output(['git', 'show', f'{BASE}:{path}']))
            paths[1].write_text(paths[1].read_text().replace('pub use inspect::Inventory;',
                                                            'pub use crate::group::JoinKey;\npub use inspect::Inventory;'))
            build('before')
            driver = paths[0].read_text()
            start = driver.index('        #[cfg(', driver.index('        if let Some(waiter) = crate::timers::deadline::hasten'))
            end = driver.index('        if by.is_some() {', start)
            paths[0].write_text(driver[:start] + driver[end:])
            build('ring')
        finally:
            for path, original in zip(paths, saved, strict=True):
                path.write_bytes(original)
        subprocess.run(['git', 'diff', '--exit-code', '--', src, paths[-1]], check=True)
        return
    patch = subprocess.check_output(['git', 'diff', '--binary', STOCK, 'HEAD', '--', src])
    if not patch:
        raise SystemExit('need a changed prototype')
    subprocess.run(['git', 'apply', '--reverse'], input=patch, check=True)
    try:
        build('before')
    finally:
        subprocess.run(['git', 'apply'], input=patch, check=True)
    subprocess.run(['git', 'diff', '--exit-code', '--', src], check=True)


def http_cpu(command, cpus, count):
    before = resource.getrusage(resource.RUSAGE_CHILDREN)
    with subprocess.Popen(['taskset', '-c', cpus, *command, 'http', str(count)], text=True,
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE) as server:
        host, port = server.stdout.readline().strip().split(':')
        b.talk((host, int(port)), b.REQUEST, count)
        server.stdin.close()
        if server.wait(timeout=60):
            raise b.defaults.Failure('HTTP probe failed')
    after = resource.getrusage(resource.RUSAGE_CHILDREN)
    return round((after.ru_utime - before.ru_utime + after.ru_stime - before.ru_stime) * 1e9)


def report(out, scratch, cpus, host, *, half_only=False, alarm_screen=False):
    def cmd(arm, binary):
        if arm in ('before', 'after', 'ring'):
            return ['env', 'PROTO_CANDIDATE_LAYOUT=shared', scratch / f'{arm}-{binary}', 'proto']
        return b.program(binary, arm)

    def rotate(arms, round):
        at = (host + round) % len(arms)
        return arms[at:] + arms[:at]

    failed = False
    with (out / 'samples.csv').open('w', newline='') as file:
        writer = csv.writer(file)
        writer.writerow(('cell', 'arm', 'round', 'tool', 'replies', 'metric', 'value'))

        def run(cell, arm, round, tool, sample):
            nonlocal failed
            try:
                replies, data = sample()
                writer.writerows((cell, arm, round, tool, replies, m, n) for m, n in data.items())
            except (b.defaults.Failure, subprocess.SubprocessError) as error:
                print(f'{cell} {arm} {round} {tool}: {error}', flush=True)
                failed = True
            file.flush()

        if alarm_screen:
            cpu_list = ','.join(map(str, cpus[0]))
            subprocess.run(['cc', '-O2', '-Wall', '-Wextra', '-Werror', 'perf/sleep_floor.c', '-o', scratch / 'floor'], check=True)
            for n in range(3):
                def floor():
                    command = ['taskset', '-c', cpu_list, scratch / 'floor']
                    count, cpu, p99, latest, voluntary, involuntary = map(int, subprocess.check_output(command, timeout=30).split())
                    if count != 3000 or not 0 <= p99 <= latest or cpu <= 0 or voluntary <= 0:
                        raise b.defaults.Failure('bad floor measurement')
                    return count, dict(cpu_ns=cpu, p99_ns=p99, latest_lateness_ns=latest, voluntary=voluntary, involuntary=involuntary)
                run('sleep', 'floor', n, 'cpu', floor)
                for population, lengths in [(1, (1000,)), (100, (50, 500)), (10000, (10, 60))]:
                    work = f'sleep-{population}'
                    for arm in rotate(ARMS, n):
                        def sample():
                            costs = []
                            for turns in lengths:
                                command = ['taskset', '-c', cpu_list, *cmd(arm, 'probe'), work, str(turns)]
                                before = resource.getrusage(resource.RUSAGE_CHILDREN)
                                raw = subprocess.check_output(command, timeout=90)
                                after = resource.getrusage(resource.RUSAGE_CHILDREN)
                                count, p99, latest = map(int, raw.split())
                                if count != turns * population or not 0 <= p99 <= latest:
                                    raise b.defaults.Failure('bad sleep population or lateness')
                                costs.append(round((sum(after[:2]) - sum(before[:2])) * 1e9))
                            row = dict(p99_ns=p99, latest_lateness_ns=latest, observations=count)
                            if len(costs) == 1:
                                return count, row  # serial CPU uses the original plain probe below
                            if costs[1] <= costs[0]:
                                raise b.defaults.Failure('no positive concurrent CPU slope')
                            return population * (lengths[1] - lengths[0]), dict(row, cpu_ns=costs[1] - costs[0],
                                                                               short_ns=costs[0], long_ns=costs[1])
                        run(work, arm, n, 'population', sample)
                        if population > 1:
                            def concurrent_calls():
                                turns = 50 if population == 100 else 3
                                small, large = (sum(b.traced(arm, work, k, probe=cmd(arm, 'probe'), cpus=cpus[0]).values())
                                                for k in (turns, 2 * turns))
                                if large <= small:
                                    raise b.defaults.Failure(f'no positive concurrent call slope: {small} to {large}')
                                return turns * population, dict(syscalls=large - small, short=small, long=large)
                            run(work, arm, n, 'strace-residual', concurrent_calls)

        cells = (*CELLS, 'single-5000', 'burst-5000') if alarm_screen else CELLS
        for case in (c for c in b.EVERY if not half_only and c[0] in cells):
            cell = case[0]
            for arm in rotate(ARMS if alarm_screen else ('ritsu', 'before', 'after'), 0):
                tools = ('strace', 'perf', 'bell') + (('scheduler',) if arm in ('before', 'after') else ())
                if cell not in CELLS or arm == 'tokio':
                    tools = ('strace',)
                for tool in tools:
                    b.WARM = 500 if tool == 'scheduler' else 0
                    raw = out / f'{cell}-{arm}-{tool}.log'
                    command = cmd(arm, 'counters' if tool == 'scheduler' else 'server')
                    run(cell, arm, 0, tool, lambda: count_sample(case, arm, cpus, scratch, tool, raw, command=command))
            if alarm_screen:
                for n in (1, 2):
                    b.WARM = 0
                    for arm in rotate(('before', 'after'), n):
                        raw = out / f'{cell}-{arm}-strace-{n}.log'
                        command = cmd(arm, 'server')
                        run(cell, arm, n, 'strace', lambda: count_sample(case, arm, cpus, scratch, 'strace', raw, command=command))
            if alarm_screen or cell == 'single-5000-64':
                b.WARM = 500
                for n in range(5):
                    for arm in rotate(ARMS, n):
                        def timing():
                            row = b.socket_sample(case, arm, cpus, server_command=cmd(arm, 'server'))
                            if not small_load_ok({**row, 'isolated': True}, cell.startswith('burst-')):
                                raise b.defaults.Failure('invalid small-load round')
                            return int(row['replies']), row
                        run(cell, arm, n, 'timing', timing)

        for work in () if half_only else ('sleep', 'http'):
            for n in range(3):
                arms = ('ritsu', 'before', 'after')
                if alarm_screen:
                    arms = (*ARMS, 'ring') if work == 'sleep' else (*arms, 'ring')
                for arm in rotate(arms, n):
                    exe = [scratch / f'http-{arm}', 'ritsu'] if work == 'http' and arm != 'ritsu' else cmd(arm, 'probe')

                    def calls():
                        before, after = (b.traced(arm, work, count, probe=exe, cpus=cpus[0]) for count in (500, 1000))
                        value = {k: (after.get(k, 0) - before.get(k, 0)) for k in before.keys() | after.keys()}
                        return 500, {'syscalls': sum(value.values()), **value}

                    run(work, arm, n, 'strace-residual', calls)

        if alarm_screen:
            for arm in rotate(ARMS, 0):
                for count in (0, 64):
                    run(f'idle-{count}', arm, 0, 'schedstat',
                        lambda: (1, idle(cmd(arm, 'probe'), cpus[0], 2, count, 2000, False)))
            for n in range(3):
                for arm in rotate(('ritsu', 'before', 'after'), n):
                    exe = cmd(arm, 'probe') if arm == 'ritsu' else [scratch / f'http-{arm}', 'ritsu']

                    def http():
                        short, long = (http_cpu(exe, cpu_list, count) for count in (500, 3000))
                        if long <= short:
                            raise b.defaults.Failure('no positive HTTP CPU slope')
                        return 2500, {'cpu_ns': long - short, 'cpu_500_ns': short, 'cpu_3000_ns': long}

                    run('http', arm, n, 'cpu', http)
                for arm in rotate((*ARMS, 'ring'), n):
                    command = ['taskset', '-c', cpu_list, *cmd(arm, 'probe')]

                    def cpu_sample():
                        elapsed = []
                        for count in (500, 3000):
                            before = resource.getrusage(resource.RUSAGE_CHILDREN)
                            subprocess.run([*command, 'sleep', str(count)], check=True, timeout=60)
                            after = resource.getrusage(resource.RUSAGE_CHILDREN)
                            cpu = after.ru_utime - before.ru_utime + after.ru_stime - before.ru_stime
                            elapsed.append(round(cpu * 1e9))
                        short, long = elapsed
                        if long <= short:
                            raise b.defaults.Failure('no positive CPU slope')
                        return 2500, {'cpu_ns': long - short, 'cpu_500_ns': short, 'cpu_3000_ns': long}

                    def lateness():
                        output = subprocess.check_output([*command, 'sleep-lateness', '1000'], text=True, timeout=60)
                        return 1000, {'latest_lateness_ns': int(output.strip())}

                    run('sleep', arm, n, 'cpu', cpu_sample)
                    run('sleep', arm, n, 'lateness', lateness)

        quota = Path(os.environ['BASELINE_SERVER_CGROUP'])
        cells = (('help-half-cpu', quota),) if half_only else (('help-one-cpu', None), ('help-half-cpu', quota))
        if alarm_screen:
            cells = (('help-two-cpu', None), *cells)
            if (quota / 'cpu.max').read_text().strip() != '50000 100000':
                raise b.defaults.Failure('unexpected quota')
        for base, path in cells:
            for work in (('help', 'held-socket', 'held-timer') if alarm_screen else ('help',)):
                cell = base.replace('help', work)
                for arm in rotate(('before', 'after'), 0):
                    def held():
                        assigned = cpus[0][:2] if base == 'help-two-cpu' else cpus[0][:1]
                        row = help_sample(cmd(arm, 'probe'), None, assigned, 2, b.HELP_BLOCKS,
                                          out / f'{cell}-{arm}.log', path, work)
                        if row['lost'] or (path and not row.get('throttled_us')):
                            raise b.defaults.Failure('lost help or no half-CPU throttling observed')
                        return b.HELP_BLOCKS, row
                    run(cell, arm, 0, 'help', held)
    return int(failed)


def trace_sleep(out, cpus):
    """Keep thread names and futex addresses, not timing results, for the serial sleep."""
    b.build_prototypes((b.CANDIDATE,))
    command = b.program('probe', b.CANDIDATE)
    for count in (500, 1000):
        subprocess.run(['taskset', '-c', ','.join(map(str, cpus)), 'strace', '-ff', '-qq', '-ttt', '-yy',
                        '-o', out / f'sleep-{count}', *command, 'sleep', str(count)], check=True, timeout=120)
    return 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--host', choices=range(1, 4), type=int, required=True)
    parser.add_argument('--out', type=Path, required=True)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument('--half-only', action='store_true', help='retry only the half-CPU hold diagnostic')
    mode.add_argument('--sleep-trace', action='store_true', help='trace thread roles in the original sleep probe')
    mode.add_argument('--alarm-screen', action='store_true', help='compare shared waits, including idle, serial sleep, HTTP and paced echo')
    args = parser.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    cpus = b.processors()
    server, client = map(b.physical_cpus, cpus)
    if not (server and client and server.isdisjoint(client)) or (args.alarm_screen and len(cpus[0]) != 2):
        raise SystemExit('need disjoint physical server and client CPUs')
    (args.out / 'placement.json').write_text(json.dumps(dict(server=cpus[0], client=cpus[1], physical_disjoint=True,
        slack_ns=int(Path('/proc/self/timerslack_ns').read_text()), kernel=os.uname().release)) + '\n')
    if args.sleep_trace:
        return trace_sleep(args.out, cpus[0])
    b.PACED_WINDOW = WINDOW
    if not args.half_only:
        b.build()
        b.run('cargo', f'+{b.RUST}', 'build', '--locked', '--release', '--bin', 'defaults_client', cwd=b.ROOT)
    with tempfile.TemporaryDirectory() as directory:
        scratch = Path(directory)
        built_pair(scratch, with_counts=not args.half_only, alarm_screen=args.alarm_screen)
        if not args.half_only:
            attempt2_http.build_pair(scratch, deadline_aware=BASE if args.alarm_screen else None)
        return report(args.out, scratch, cpus, args.host, half_only=args.half_only, alarm_screen=args.alarm_screen)


if __name__ == '__main__':
    raise SystemExit(main())
