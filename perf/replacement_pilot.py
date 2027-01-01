"""Count the two attempt 1 misses, or pilot restoring immediate delivery calls."""
import argparse
import csv
import json
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

import baseline as b
import defaults
from replacement_judge import small_load_ok
from socket_calls import counts

STOCK = 'a7e91fa624f75ec4da6a4164a7fa48fc81f7ed3645b176ddef5b8e4b84eacd1c'
WAKE_CUT = '0ccb8410e6d7f96db06e053b1bc8f90eb847ba990ea78d35a4f88d3f88a00400'
RUNTIME = 'crates/ritsu-core-proto/src/runtime.rs'
CELLS = ('burst-5000-64', 'single-5000-64')
IMMEDIATE = 'immediate'
WINDOW = 10000


def build_immediate(scratch):
    """Build both variants at the same checkout path; the patch is not a candidate commit."""
    for counted in (False, True):
        name = 'counts' if counted else 'timing'
        shutil.copy2(b.built(b.CANDIDATE, counted) / 'release/server', scratch / name)
    shutil.copy2(b.built(b.CANDIDATE) / 'release/probe', scratch / 'probe')
    patch = subprocess.check_output(['git', 'diff', f'{WAKE_CUT}^', WAKE_CUT, '--', RUNTIME])
    if not patch:
        raise SystemExit('missing delivery wake cut')
    subprocess.run(['git', 'apply', '--reverse'], input=patch, check=True)
    try:
        for counted in (False, True):
            b.build_prototypes((b.CANDIDATE,), counters=counted)
            name = 'counts' if counted else 'timing'
            shutil.copy2(b.built(b.CANDIDATE, counted) / 'release/server', scratch / f'immediate-{name}')
        shutil.copy2(b.built(b.CANDIDATE) / 'release/probe', scratch / 'immediate-probe')
    finally:
        subprocess.run(['git', 'apply'], input=patch, check=True)
    subprocess.run(['git', 'diff', '--exit-code', '--', RUNTIME], check=True)


def server_command(arm, scratch, counted=False):
    if arm == IMMEDIATE:
        return ['env', 'PROTO_CANDIDATE_LAYOUT=shared', scratch / ('immediate-counts' if counted else 'immediate-timing'), 'proto']
    if arm == b.CANDIDATE and (scratch / 'timing').exists():
        return ['env', 'PROTO_CANDIDATE_LAYOUT=shared', scratch / ('counts' if counted else 'timing'), 'proto']
    return b.program('server', arm, counters=counted)


def stat_counts(text):
    values = {}
    for line in text.splitlines():
        fields = line.split(',')
        if len(fields) >= 3 and fields[2] in ('context-switches', 'cpu-migrations') and fields[0].strip().isdecimal():
            values[fields[2]] = int(fields[0])
    if len(values) != 2:
        raise defaults.Failure('perf did not supply both software counters')
    return values


def scheduler_counts(server):
    server.send('counts')
    return {line[1]: int(line[2]) for line in server.expect('counted')[1] if line[0] == 'count'}


def count_sample(case, arm, cpus, scratch, tool, raw):
    _, conns, payload, load, mode = case
    command = server_command(arm, scratch, counted=tool == 'scheduler')
    if tool == 'strace':
        command = ['strace', '-f', '-qq', '-c', '-o', raw, *command]
    elif tool == 'bell':
        command = ['strace', '-f', '-qq', '-yy', '-e', 'trace=write', '-o', raw, *command]
    elif tool == 'perf':
        command = ['perf', 'stat', '--no-big-num', '-x,', '-o', raw, '-e', 'context-switches,cpu-migrations', '--', *command]
    server = defaults.Child(cpus[0], *command, b.WORKERS, payload, mode)
    client = None
    try:
        address, _ = server.expect('listening')
        client = b.load_client(cpus[1], address[0], conns, payload, load, WINDOW)
        client.expect('connected')
        server.send('noise')
        client.send('go')
        client.expect('begin')
        before = scheduler_counts(server) if tool == 'scheduler' else {}
        client.expect('end')
        after = scheduler_counts(server) if tool == 'scheduler' else {}
        _, lines = client.expect('done')
        replies = next(int(line[1]) for line in lines if line[0] == 'replies')
        if replies != 50_000:
            raise defaults.Failure(f'expected 50000 checked replies, got {replies}')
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
    else:
        if not before or before.keys() != after.keys() or after['polls'] <= before['polls']:
            raise defaults.Failure('incomplete scheduler counters')
        raw.write_text(json.dumps([before, after]) + '\n')
        values = {key: after[key] - before[key] for key in before}
    return replies, values


def collect(out, scratch, cpus, host, pilot):
    arms = ('ritsu', 'tokio', b.CANDIDATE, IMMEDIATE) if pilot else ('ritsu', b.CANDIDATE)
    failures = 0
    with (out / 'samples.csv').open('w', newline='') as file:
        writer = csv.writer(file)
        writer.writerow(('cell', 'arm', 'round', 'tool', 'replies', 'metric', 'value'))
        cases = [case for case in b.EVERY if case[0] in CELLS]
        if sorted(case[0] for case in cases) != sorted(CELLS):
            raise SystemExit('expected exactly the two stage 1 cells')
        for case in cases:
            for number in range(5 if pilot else 1):
                pivot = (host + number) % len(arms)
                for arm in arms[pivot:] + arms[:pivot]:
                    tools = ['timing'] if pilot else ['perf', 'strace', 'bell']
                    if arm in (b.CANDIDATE, IMMEDIATE) and number == 0:
                        tools += ['scheduler'] + (['bell'] if pilot else [])
                    for tool in tools:
                        raw = out / f'{case[0]}-{arm}-{number}-{tool}.log'
                        try:
                            # Full-process OS counts include setup/teardown; start load without warmup.
                            b.WARM = 500 if tool in ('timing', 'scheduler') else 0
                            if tool == 'timing':
                                row = b.socket_sample(case, arm, cpus, server_command=server_command(arm, scratch))
                                # main checks the same physical placement before calling collect.
                                if not small_load_ok({**row, 'isolated': True}, case[0].startswith('burst')):
                                    raise defaults.Failure('invalid light-load round')
                                replies, values = int(row['replies']), row
                            else:
                                replies, values = count_sample(case, arm, cpus, scratch, tool, raw)
                        except (defaults.Failure, subprocess.SubprocessError) as error:
                            failures += 1
                            print(f'{case[0]} {arm} {number} {tool}: {error}', flush=True)
                            continue
                        writer.writerows((case[0], arm, number, tool, replies, key, value) for key, value in values.items())
                        file.flush()
        if pilot:
            for scene in b.BLOCKED_HELP:
                for arm, exe in ((b.CANDIDATE, 'probe'), (IMMEDIATE, 'immediate-probe')):
                    command = ['env', 'PROTO_CANDIDATE_LAYOUT=shared', scratch / exe, 'proto']
                    try:
                        row = b.rescue_probe(scene, arm, cpus, command=command)
                    except (defaults.Failure, subprocess.SubprocessError) as error:
                        failures += 1
                        print(f'{scene} {arm}: {error}', flush=True)
                        continue
                    writer.writerows((scene, arm, 0, 'help', b.RESCUE_STARTS, key, value) for key, value in row.items())
    return bool(failures)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('group', choices=('counts', 'pilot'))
    p.add_argument('--host', type=int, choices=range(1, 4), required=True)
    p.add_argument('--out', type=Path, required=True)
    args = p.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    pilot = args.group == 'pilot'
    subprocess.run(['git', 'diff', '--exit-code', STOCK, '--', 'crates', 'Cargo.toml', 'Cargo.lock',
                    'perf/baseline/src', 'perf/baseline/Cargo.toml', 'perf/src', 'perf/Cargo.toml'], check=True)
    b.PACED_WINDOW = WINDOW
    b.build()
    b.run('cargo', f'+{b.RUST}', 'build', '--locked', '--release', '--bin', 'defaults_client', cwd=b.ROOT)
    b.build_prototypes((b.CANDIDATE,))
    b.build_prototypes((b.CANDIDATE,), counters=True)
    with tempfile.TemporaryDirectory() as directory:
        scratch = Path(directory)
        if pilot:
            build_immediate(scratch)
        cpus = b.processors()
        server, client = map(b.physical_cpus, cpus)
        if not (server and client and server.isdisjoint(client)):
            raise SystemExit('need disjoint physical server and client CPUs')
        (args.out / 'placement.json').write_text(json.dumps(dict(server=cpus[0], client=cpus[1], physical_disjoint=True)) + '\n')
        return collect(args.out, scratch, cpus, args.host, pilot)


if __name__ == '__main__':
    raise SystemExit(main())
