"""Count the attempt 1 misses, diagnose burst cost, or pilot immediate delivery calls."""
import argparse
import csv
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

import baseline as b
import defaults
import replacement_cost as cost
from replacement_judge import small_load_ok
from socket_calls import counts

STOCK = 'a7e91fa624f75ec4da6a4164a7fa48fc81f7ed3645b176ddef5b8e4b84eacd1c'
WAKE_CUT = '0ccb8410e6d7f96db06e053b1bc8f90eb847ba990ea78d35a4f88d3f88a00400'
RUNTIME = 'crates/ritsu-core-proto/src/runtime.rs'
CELLS = ('burst-5000-64', 'single-5000-64')
BURST = ('burst-5000-64',)
IMMEDIATE = 'immediate'
WINDOW = 10000


def build_immediate(scratch, *, with_counts=True):
    """Build both variants at the same checkout path; the patch is not a candidate commit."""
    builds = (False, True) if with_counts else (False,)
    for counted in builds:
        name = 'counts' if counted else 'timing'
        shutil.copy2(b.built(b.CANDIDATE, counted) / 'release/server', scratch / name)
    shutil.copy2(b.built(b.CANDIDATE) / 'release/probe', scratch / 'probe')
    patch = subprocess.check_output(['git', 'diff', f'{WAKE_CUT}^', WAKE_CUT, '--', RUNTIME])
    if not patch:
        raise SystemExit('missing delivery wake cut')
    subprocess.run(['git', 'apply', '--reverse'], input=patch, check=True)
    try:
        for counted in builds:
            b.build_prototypes((b.CANDIDATE,), counters=counted)
            name = 'counts' if counted else 'timing'
            shutil.copy2(b.built(b.CANDIDATE, counted) / 'release/server', scratch / f'immediate-{name}')
        shutil.copy2(b.built(b.CANDIDATE) / 'release/probe', scratch / 'immediate-probe')
    finally:
        subprocess.run(['git', 'apply'], input=patch, check=True)
    subprocess.run(['git', 'diff', '--exit-code', '--', RUNTIME], check=True)


def server_command(arm, scratch, counted=False):
    trial = scratch / arm / ('counts' if counted else 'timing')
    if trial.is_file():
        return ['env', 'PROTO_CANDIDATE_LAYOUT=shared', trial, 'proto']
    if arm == IMMEDIATE:
        return ['env', 'PROTO_CANDIDATE_LAYOUT=shared', scratch / ('immediate-counts' if counted else 'immediate-timing'), 'proto']
    if arm == b.CANDIDATE and (scratch / 'timing').exists():
        return ['env', 'PROTO_CANDIDATE_LAYOUT=shared', scratch / ('counts' if counted else 'timing'), 'proto']
    if arm == 'tokio' and counted:
        return [scratch / 'tokio-metrics/release/server', arm]
    return b.program('server', arm, counters=counted)


def stat_counts(text):
    values = cost.perf_values(text, cost.SOFTWARE)
    if len(values) != len(cost.SOFTWARE):
        raise defaults.Failure('perf did not supply both software counters')
    return values


def scheduler_counts(server, arm):
    server.send('tokio-metrics' if arm == 'tokio' else 'counts')
    return {line[1]: int(line[2]) for line in server.expect('counted')[1] if line[0] == 'count'}


def count_sample(case, arm, cpus, scratch, tool, raw, *, pmu=(), validate=False):
    _, conns, payload, load, mode = case
    command = server_command(arm, scratch, counted=tool == 'scheduler')
    if tool == 'strace':
        command = ['strace', '-f', '-qq', '-c', '-o', raw, *command]
    elif tool == 'bell':
        command = ['strace', '-f', '-qq', '-yy', '-e', 'trace=write', '-o', raw, *command]
    elif tool in ('perf', 'pmu'):
        events = cost.SOFTWARE if tool == 'perf' else pmu
        command = ['perf', 'stat', '--no-big-num', '-x,', '-o', raw, '-e', ','.join(events), '--', *command]
    elif tool == 'futex':
        if list(raw.parent.glob(f'{raw.name}.*')):
            raise defaults.Failure('use a fresh output directory for futex traces')
        command = ['strace', '-ff', '-qq', '-e', 'trace=futex', '-o', raw, *command]
    elif tool == 'callgrind':
        command = ['valgrind', '-q', '--tool=callgrind', f'--callgrind-out-file={raw}', *command]
    elif tool == 'stacks':
        clock = 'cycles' if {'cycles:u', 'cycles:k'} <= set(pmu) else 'cpu-clock'
        data = raw.with_suffix('.data')
        command = ['perf', 'record', '-F', '499', '-e', f'{clock}:u,{clock}:k', '--call-graph', 'dwarf,4096',
                   '-o', data, '--', *command]
    server = defaults.Child(cpus[0], *command, b.WORKERS, payload, mode)
    client = None
    try:
        address, _ = server.expect('listening')
        client = b.load_client(cpus[1], address[0], conns, payload, load, WINDOW)
        client.expect('connected')
        server.send('noise')
        client.send('go')
        client.expect('begin')
        if tool == 'scheduler':
            before = scheduler_counts(server, arm)
        elif tool == 'threads':
            idle_before, before = cost.idle_usage(cpus[0]), cost.threads(server.process.pid)
        client.expect('end')
        if tool == 'scheduler':
            after = scheduler_counts(server, arm)
        elif tool == 'threads':
            after, idle_after = cost.threads(server.process.pid), cost.idle_usage(cpus[0])
        _, lines = client.expect('done')
        replies = next(int(line[1]) for line in lines if line[0] == 'replies')
        if replies != 50_000:
            raise defaults.Failure(f'expected 50000 checked replies, got {replies}')
        arrivals = {}
        if validate:
            sent, near = next((int(line[1]), float(line[2])) for line in lines if line[0] == 'arrivals')
            lag = next(float(line[3]) for line in lines if line[0] == 'lag')
            if sent != replies or near < .75 or lag > 100:
                raise defaults.Failure(f'invalid burst: sent={sent}, near={near}, launch_p99_us={lag}')
            arrivals = dict(sent=sent, near=near, launch_p99_us=lag)
        server.send('quit')
        if server.process.wait(timeout=10):
            raise defaults.Failure(f'{tool} server exited unsuccessfully')
    finally:
        if client:
            client.close()
        if server.process.poll() is None:
            server.process.stdin.close()
            try:
                server.process.wait(timeout=10)
            except subprocess.TimeoutExpired:
                server.close()
    if tool == 'strace':
        calls = counts(raw)
        if not any(name.startswith('epoll_') for name in calls):
            raise defaults.Failure('strace did not cover the event queue')
        values = {'syscalls': sum(value[0] for value in calls.values()), **{name: value[0] for name, value in calls.items()}}
    elif tool == 'bell':
        values = {'eventfd_writes': sum(bool(re.search(r'\bwrite\(\d+<anon_inode:\[eventfd\]>', line))
                                         for line in raw.read_text().splitlines())}
    elif tool == 'perf':
        values = stat_counts(raw.read_text())
    elif tool == 'pmu':
        values = cost.perf_values(raw.read_text(), pmu)
        if values.keys() != set(pmu):
            raise defaults.Failure('PMU events were missing or multiplexed')
    elif tool == 'futex':
        values = cost.futex_wakes(list(raw.parent.glob(f'{raw.name}.*')))
    elif tool == 'callgrind':
        match = re.search(r'^totals: (\d+)\s*$', raw.read_text(), re.M)
        if not match or not int(match[1]):
            raise defaults.Failure('missing Callgrind instruction total')
        values = {'callgrind_user_instructions': int(match[1])}
    elif tool == 'stacks':
        with raw.open('w') as stacks:
            subprocess.run(['perf', 'script', '-i', data, '-F', 'comm,tid,event,period,ip,sym,dso'],
                           stdout=stacks, check=True)
        if not raw.stat().st_size:
            raise defaults.Failure('empty perf stack profile')
        values = dict(stack_profile=clock)
    elif tool == 'threads':
        values, deltas = cost.thread_deltas(before, after, idle_before, idle_after)
        raw.write_text(json.dumps(dict(before=before, after=after, deltas=deltas,
                                       idle_before=idle_before, idle_after=idle_after)) + '\n')
    else:
        required = {'moves', 'idle_exits'} if arm == 'tokio' else {'moves', 'calls', 'sleeps', 'polls'}
        if not required <= before.keys() or before.keys() != after.keys() or any(after[k] < before[k] for k in before):
            raise defaults.Failure('incomplete scheduler counters')
        if arm != 'tokio' and after['polls'] <= before['polls']:
            raise defaults.Failure('missing steady-window polls')
        raw.write_text(json.dumps([before, after]) + '\n')
        values = {key: after[key] - before[key] for key in before}
    return replies, {**values, **arrivals}


def help_rows(out, scratch, server_cpus, *, probes=None):
    from swap_checks import help_sample

    if probes is None:
        probes = ((b.CANDIDATE, scratch / 'probe'), (IMMEDIATE, scratch / 'immediate-probe'))
    for arm, exe in probes:
        command = ['env', 'PROTO_CANDIDATE_LAYOUT=shared', exe, 'proto']
        for scene in b.BLOCKED_HELP:
            yield scene, arm, b.RESCUE_STARTS, b.rescue_probe(scene, arm, server_cpus, command=command)
        row = help_sample(command, None, server_cpus[:1], b.WORKERS, b.HELP_BLOCKS, out / f'{arm}-held.log')
        if row['lost']:
            raise defaults.Failure(f'{arm} lost {row["lost"]} in the held probe')
        yield 'help-one-cpu', arm, b.HELP_BLOCKS, row


def trials(host, group, pmu):
    def rotate(arms, round_number):
        pivot = (host + round_number) % len(arms)
        return arms[pivot:] + arms[:pivot]

    if group == 'burst-cost':
        arms = ('ritsu', 'tokio', b.CANDIDATE)
        for number in range(3):
            for arm in rotate(arms, number):
                yield number, arm, 'timing'
        tools = ['threads', 'perf', 'strace', 'futex', 'scheduler', 'stacks']
        if pmu:
            tools.append('pmu')
        if 'instructions:u' not in pmu:
            tools.append('callgrind')
        for index, tool in enumerate(tools):
            for arm in rotate(arms, index):
                if tool != 'scheduler' or arm != 'ritsu':
                    yield 0, arm, tool
    elif group != 'help':
        pilot = group == 'pilot'
        arms = ('ritsu', 'tokio', b.CANDIDATE, IMMEDIATE) if pilot else ('ritsu', b.CANDIDATE)
        for number in range(5 if pilot else 1):
            for arm in rotate(arms, number):
                tools = ['timing'] if pilot else ['perf', 'strace', 'bell']
                if arm in (b.CANDIDATE, IMMEDIATE) and number == 0:
                    tools += ['scheduler'] + (['bell'] if pilot else [])
                for tool in tools:
                    yield number, arm, tool


def collect(out, scratch, cpus, host, group, pmu=()):
    diagnose = group == 'burst-cost'
    failures = 0
    with (out / 'samples.csv').open('w', newline='') as file:
        writer = csv.writer(file)
        writer.writerow(('cell', 'arm', 'round', 'tool', 'replies', 'metric', 'value'))
        cells = BURST if diagnose else CELLS
        cases = [case for case in b.EVERY if case[0] in cells]
        if sorted(case[0] for case in cases) != sorted(cells):
            raise SystemExit('missing or duplicate stage 1 cells')
        for case in cases:
            for number, arm, tool in trials(host, group, pmu):
                raw = out / f'{case[0]}-{arm}-{number}-{tool}.log'
                try:
                    # Full-process OS counts include setup/teardown; start load without warmup.
                    b.WARM = 500 if tool in ('timing', 'scheduler', 'threads') else 0
                    if tool == 'timing':
                        row = b.socket_sample(case, arm, cpus, server_command=server_command(arm, scratch))
                        # main checks the same physical placement before calling collect.
                        if not small_load_ok({**row, 'isolated': True}, case[0].startswith('burst')):
                            raise defaults.Failure('invalid light-load round')
                        replies, values = int(row['replies']), row
                        if diagnose and replies != 50_000:
                            raise defaults.Failure(f'expected 50000 checked replies, got {replies}')
                    else:
                        replies, values = count_sample(case, arm, cpus, scratch, tool, raw,
                                                       pmu=pmu, validate=diagnose)
                except (defaults.Failure, OSError, subprocess.SubprocessError) as error:
                    failures += 1
                    message = f'{case[0]} {arm} {number} {tool}: {error}'
                    print(message, flush=True)
                    if diagnose:
                        with (out / 'failures.log').open('a') as errors:
                            errors.write(message + '\n')
                    continue
                writer.writerows((case[0], arm, number, tool, replies, key, value) for key, value in values.items())
                file.flush()
        if group == 'help':
            for scene, arm, count, row in help_rows(out, scratch, cpus[0]):
                writer.writerows((scene, arm, 0, 'help', count, key, value) for key, value in row.items())
                file.flush()
    return bool(failures)


def build_tokio_metrics(scratch):
    tree = scratch / 'stock'
    tree.mkdir()
    archive = subprocess.check_output(['git', 'archive', STOCK])
    subprocess.run(['tar', '-x', '-C', tree], input=archive, check=True)
    patch = Path(__file__).with_name('replacement-tokio-metrics.patch').resolve()
    subprocess.run(['git', 'apply', patch], cwd=tree, check=True)
    flags = (os.environ.get('RUSTFLAGS', '') + ' --cfg tokio_unstable').strip()
    b.run('cargo', f'+{b.RUST}', 'build', '--locked', '--release', '--bin', 'server',
          '--target-dir', scratch / 'tokio-metrics', cwd=tree / 'perf/baseline',
          env=os.environ | {'RUSTFLAGS': flags})


def probe_pmu(out):
    raw = out / 'pmu-probe.log'
    with (out / 'pmu-probe.stderr').open('w') as errors:
        subprocess.run(['perf', 'stat', '--no-big-num', '-x,', '-o', raw, '-e', ','.join(cost.PMU),
                        '--', 'true'], stderr=errors, check=False)
    return tuple(cost.perf_values(raw.read_text(), cost.PMU)) if raw.exists() else ()


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('group', choices=('counts', 'pilot', 'help', 'burst-cost'))
    p.add_argument('--host', type=int, choices=range(1, 4), required=True)
    p.add_argument('--out', type=Path, required=True)
    args = p.parse_args()
    diagnose = args.group == 'burst-cost'
    if diagnose and not b.LINUX:
        p.error('burst-cost requires native Linux hosts')
    args.out.mkdir(parents=True, exist_ok=True)
    if diagnose and any(args.out.iterdir()):
        p.error('burst-cost requires a fresh output directory')
    subprocess.run(['git', 'diff', '--exit-code', STOCK, '--', 'crates', 'Cargo.toml', 'Cargo.lock',
                    'perf/baseline/src', 'perf/baseline/Cargo.toml', 'perf/baseline/Cargo.lock',
                    'perf/src', 'perf/Cargo.toml', 'perf/Cargo.lock',
                    ':(exclude)crates/ritsu-core-proto/tests/lookout_park.rs'], check=True)
    b.PACED_WINDOW = WINDOW
    pmu = probe_pmu(args.out) if diagnose else ()
    if args.group != 'help':
        if diagnose:
            b.run('cargo', f'+{b.RUST}', 'build', '--locked', '--release', '--bin', 'server',
                  '--bin', 'multicore_client', cwd=b.HOME)
        else:
            b.build()
        b.run('cargo', f'+{b.RUST}', 'build', '--locked', '--release', '--bin', 'defaults_client', cwd=b.ROOT)
    b.build_prototypes((b.CANDIDATE,))
    if args.group != 'help':
        b.build_prototypes((b.CANDIDATE,), counters=True)
    with tempfile.TemporaryDirectory() as directory:
        scratch = Path(directory)
        if diagnose:
            build_tokio_metrics(scratch)
        elif args.group != 'counts':
            build_immediate(scratch, with_counts=args.group != 'help')
        cpus = b.processors()
        server, client = map(b.physical_cpus, cpus)
        if not (server and client and server.isdisjoint(client)):
            raise SystemExit('need disjoint physical server and client CPUs')
        (args.out / 'placement.json').write_text(json.dumps(dict(server=cpus[0], client=cpus[1], physical_disjoint=True)) + '\n')
        return collect(args.out, scratch, cpus, args.host, args.group, pmu)


if __name__ == '__main__':
    raise SystemExit(main())
