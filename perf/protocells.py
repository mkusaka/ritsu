"""Paired protocol replacement cells. Only --smoke is intended for local use."""
import argparse
from contextlib import ExitStack
import csv
import hashlib
import itertools
import json
import os
from pathlib import Path
import platform
import re
import shutil
import signal
import statistics
import subprocess
import sys
import tempfile
import time

from h2 import ROOT, delta, process, snapshot

ARMS = ('present', 'candidate', 'tokio')
CONTROL_ARMS = ('present', 'present-again', 'tokio')
SHIPPED = ('h1', 'h1-tls', 'ws', 'ws-tls', 'h2', 'h2-tls')
PROTOCOLS = SHIPPED + ('h2-native', 'h2-native-tls')
CELLS = {
    '64': (64, 64, 2000), '16k': (16384, 16384, 500),
    'upload': (1 << 20, 64, 100), 'download': (64, 1 << 20, 100),
    'fresh': (64, 64, 500),
}
OPEN_CELLS = {
    ('x86_64', 'closed'): r'(?:.*/(?:64|download|fresh)|h2(?:-tls)?/16k)/closed',
    ('x86_64', 'paced'): r'(?:h1/(?:upload|download)|h1-tls/(?:16k|upload|download)|ws-tls/16k|h2/(?:64|download))/paced',
    ('aarch64', 'closed'): r'(?:(?:h1|h1-tls|ws|ws-tls|h2-tls)/fresh|(?:h1|h1-tls|ws|h2)/download|ws/64)/closed',
    ('aarch64', 'paced'): r'ws-tls/download/paced',
}
PLACEMENT = {'x86_64': (1, 4), 'aarch64': (2, 8)}  # Server workers, target closed client cores.
PACER_LEAD_US = 175
SPLIT_LOADS = ('moderate', 'capacity')
REPRESENTATIVES = {('h2', '64'): 128000, ('h1', 'upload'): 4096,
                   ('ws-tls', 'download'): 4096, ('h1-tls', 'fresh'): 8192}  # Closed counts.
STAGE2_PACED = ('ws-tls', 'download', 'paced')  # The only reusable cell from 53340383167.
RUNTIME = tuple('crates/' + name for name in ('ritsu', 'ritsu-macros', 'verus-async', 'verus-memory'))
FIELDS = ('host protocol cell load round arm offered requests accepted replied_connections errors '
          'elapsed_ns cpu_ns_per_request p99_ns p999_ns lag99_ns pacer_lag99_ns pickup99_ns client_cpu '
          'rps upload_Bps download_Bps accepted_per_s replied_connections_per_s valid failure').split()


def candidate_layout(prototype):
    if not prototype:
        return None
    layout = os.environ.get('PROTO_CANDIDATE_LAYOUT', 'shared')
    if layout not in ('shared', 'owned'):
        raise ValueError('PROTO_CANDIDATE_LAYOUT must be shared or owned')
    return layout


def git(where, *args):
    return subprocess.check_output(['git', '-C', where, *args], text=True).strip()


def revision(value):
    path = Path(value).resolve()
    if path.is_dir():
        if git(path, 'status', '--porcelain', '--untracked-files=no'):
            raise ValueError('candidate checkout has tracked changes; pass a commit to use its committed tree')
        return path, git(path, 'rev-parse', 'HEAD')
    return ROOT, git(ROOT, 'rev-parse', '--verify', '--end-of-options', f'{value}^{{commit}}')


def archive(where, rev, dest, *paths):
    with subprocess.Popen(['git', '-C', where, 'archive', rev, *paths], stdout=subprocess.PIPE) as src:
        subprocess.run(['tar', '-xf', '-', '-C', dest], stdin=src.stdout, check=True)
        if src.wait():
            raise RuntimeError('git archive failed')


def build(candidate, base, target, binaries, smoke, census=False, prototype=False, *, arms=ARMS):
    source = ROOT
    if 'candidate' in arms and not prototype:
        # Replace only the core's path packages, not the protocol or peer sources.
        source = binaries / 'source'
        source.mkdir()
        archive(ROOT, base, source)
        for path in RUNTIME:
            shutil.rmtree(source / path)
        archive(*candidate, source, *RUNTIME)
        shutil.copy2(ROOT / 'perf/lse-probe.rs', source / 'perf/lse-probe.rs')
        for relative in ('Cargo.toml', 'Cargo.lock', 'src'):
            current = ROOT / 'perf/receive' / relative
            other = source / 'perf/receive' / relative
            if current.is_dir():
                shutil.rmtree(other)
                shutil.copytree(current, other)
            else:
                shutil.copy2(current, other)
    built = {}
    toolchain = os.environ.get('BASELINE_RUST', 'stable')
    for arm in arms:
        if arm == 'present-again':
            built[arm] = built['present']
            continue
        manifest = (source if arm == 'candidate' else ROOT) / 'perf/receive/Cargo.toml'
        features = (['census'] if census else []) + (['replacement-candidate'] if prototype and arm == 'candidate' else [])
        print(f'build {arm}', file=sys.stderr, flush=True)
        subprocess.run(['cargo', '+' + toolchain, 'build', '--locked', '--manifest-path', manifest,
                        '--target-dir', target, '--bin', 'protocells', *(['--features', ','.join(features)] if features else []),
                        *([] if smoke else ['--release'])],
                       env={**os.environ, 'PROTOCELLS_ARM': arm}, check=True)
        binary = binaries / arm
        shutil.copy2(target / ('debug' if smoke else 'release') / 'protocells', binary)
        if subprocess.check_output([binary, 'arm'], text=True).strip() != arm:
            raise RuntimeError(f'wrong build for {arm}')
        built[arm] = binary
    return built


def core_groups():
    physical = {}
    for cpu in sorted(os.sched_getaffinity(0)):
        siblings = Path(f'/sys/devices/system/cpu/cpu{cpu}/topology/thread_siblings_list').read_text().strip()
        physical.setdefault(siblings, []).append(str(cpu))
    return list(physical.values())


def physical_cores():
    return [group[0] for group in core_groups()]


def split_placement(groups, arch, load):
    if load == 'capacity' and arch != 'aarch64':
        raise ValueError('free capacity calibration requires ARM64')
    needed = 3 if load == 'capacity' else 2
    if arch == 'x86_64':
        clients = groups[1][:2] if len(groups) > 1 else []
    else:
        clients = [g[0] for g in groups[1:1 + needed]]
    if len(clients) != needed:
        raise ValueError('insufficient physical cores or client siblings for the split calibration')
    return groups[0][0], clients, 1


def calibration_cells(arch, load, repair=False):
    if repair and load not in SPLIT_LOADS:
        raise ValueError('repair only covers the split calibration')
    if load in SPLIT_LOADS:
        # Only ARM64 WSS capacity qualified in run 53345693753.
        return [(p, c, load) for p, c in REPRESENTATIVES
                if not (repair and load == 'capacity' and p == 'ws-tls')]
    pattern = re.compile(OPEN_CELLS[arch, load])
    return [k for k in itertools.product(SHIPPED, CELLS, (load,)) if pattern.fullmatch('/'.join(k))]


def repair_window(load):
    return 8 if load == 'moderate' else 4


def request_count(protocol, cell, load, seconds):
    # Closed windows are count-based: two nominal seconds denote the original batch.
    if load == 'capacity':
        return REPRESENTATIVES[protocol, cell] * seconds // 2
    return CELLS[cell][2] * seconds


def on_target(load, cell, row):
    from replacement_judge import num

    if load == 'moderate':
        rate = CELLS[cell][2]
        return .99 * rate <= (num(row.get('rps')) or 0) <= 1.01 * rate
    if load == 'capacity':
        elapsed = num(row.get('elapsed_ns'))
        cpu = num(row.get('cpu_ns_per_request'))
        return (elapsed is not None and elapsed >= 1_000_000_000 and cpu is not None
                and cpu * int(row['requests']) >= .95 * elapsed)
    return True


def placement(smoke, one_worker=False):
    """CPUs of the server, the CPU of the client, the workers, and a second CPU for a client."""
    if smoke:
        return None, None, 1, None
    physical, siblings_of = {}, {}
    for cpu in sorted(os.sched_getaffinity(0)):
        siblings = Path(f'/sys/devices/system/cpu/cpu{cpu}/topology/thread_siblings_list').read_text().strip()
        physical.setdefault(siblings, cpu)
        siblings_of.setdefault(siblings, []).append(cpu)
    cores = list(physical.values())
    if len(cores) < 2:
        raise ValueError('need separate physical cores for the server and client')
    server = cores[1:2 if one_worker else 3]
    # A free core, or the other thread of the client's core (never a server sibling).
    spare = (cores[1 + len(server):] + next(iter(siblings_of.values()))[1:])[:1]
    return ','.join(map(str, server)), str(cores[0]), len(server), str(spare[0]) if spare else None


def control_placement(cores, arch, load):
    workers, wide = PLACEMENT[arch]
    return ','.join(cores[:workers]), cores[workers:workers + (2 if load == 'paced' else wide)], workers


def distribute(cpus, lanes, requests):
    return [(cpu, lanes // len(cpus) + (i < lanes % len(cpus)), requests // len(cpus) + (i < requests % len(cpus)))
            for i, cpu in enumerate(cpus)]


def stats(server):
    print('stats', file=server.stdin, flush=True)
    accepted, closed, replies, errors = map(int, server.stdout.readline().split(','))
    return accepted, closed, replies, errors


def settled(server, expected, closed):
    until = time.monotonic() + 5
    while True:
        result = stats(server)
        accepted, finished, replies, errors = result
        if (accepted, finished, replies, errors) == (expected[0], closed, expected[1], 0):
            return result
        if errors or accepted > expected[0] or replies > expected[1] or time.monotonic() >= until:
            raise ValueError(f'server counts {result}; expected {(expected[0], closed, expected[1], 0)}')
        time.sleep(.01)


def quantile(sorted_samples, percentile):
    return sorted_samples[(len(sorted_samples) * percentile + 999) // 1000 - 1]


def sample(built, arm, protocol, cell, load, cpus, smoke, seconds, *, headroom=False, width=16,
           lead=PACER_LEAD_US, legacy=False, spare=None, serial=False, stall=False):
    up, down, offered = CELLS[cell]
    fresh = cell == 'fresh'
    lanes = 1 if serial else 2 if smoke else 4 if load == 'moderate' else width
    requests = 4 if smoke else request_count(protocol, cell, load, seconds)
    rate = (100 if smoke else offered) if load in ('paced', 'moderate') else 0
    server_cpu, client_cpus, workers = cpus
    split = headroom and not rate and not smoke
    isolated = headroom and rate and not smoke
    if not client_cpus or (isolated and len(client_cpus) != 2):
        raise ValueError('insufficient disjoint physical cores for the original worker width and client placement')
    threads = 2 if legacy and load == 'closed' and cell != 'upload' and not (split or serial) else 1
    client_cpu = client_cpus[0]
    if threads == 2 and not smoke:
        client_cpu += ',' + spare
    shards = distribute(client_cpus, lanes, requests) if split else [(client_cpu, lanes, requests)]
    server_binary = built[arm]
    client_binary = server_binary if smoke else built['tokio']
    # Compare native H2 against the exact same Hyper/Tokio workload, not a fourth core.
    server_protocol = protocol.replace('-native', '') if arm == 'tokio' else protocol
    with tempfile.TemporaryDirectory() as folder:
        cert = Path(folder) / 'cert.der'
        with process(server_binary, server_cpu, 'server', server_protocol, str(up), str(down), cert, str(workers)) as server:
            port = str(int(server.stdout.readline()))
            with ExitStack() as processes:
                clients = []
                for cores, concurrency, total in shards:
                    command = (client_binary, 'client', server_protocol, str(up), str(down), cert, port,
                               str(concurrency), str(total), str(rate), str(fresh).lower(), str(smoke).lower(),
                               str(threads), str(split).lower(), str(lead if isolated else 0))
                    if isolated or (legacy and rate and not smoke):
                        command = ('bash', '-ec', 'printf "1\\n" > /proc/self/timerslack_ns; exec "$@"', 'paced-client', *command)
                    clients.append(processes.enter_context(process(command[0], cores, *command[1:])))

                pacer = None
                starts = []

                def barrier(label):
                    nonlocal pacer
                    for client in clients:
                        if client.stdout.readline().strip() != label:
                            raise ValueError(f'missing client {label} barrier')
                    if label == 'ready':
                        settled(server, (lanes, lanes), lanes if fresh else 0)
                        if isolated:
                            tasks = Path(f'/proc/{clients[0].pid}/task')
                            pacer, = [task.name for task in tasks.iterdir() if (task / 'comm').read_text().strip() == 'protocol-pacer']
                            target = {int(client_cpus[1])}
                            os.sched_setaffinity(int(pacer), target)
                            if os.sched_getaffinity(int(pacer)) != target:
                                raise ValueError('pacer affinity did not stick')
                    counts = None if smoke else (snapshot(server), [snapshot(client) for client in clients])
                    for client in clients:
                        if label == 'ready':
                            starts.append(time.monotonic_ns())
                        print('go', file=client.stdin, flush=True)
                    return counts

                before = barrier('ready')
                if stall:
                    time.sleep(.25)
                    clients[0].send_signal(signal.SIGSTOP)
                    try:
                        time.sleep(.15)
                    finally:
                        clients[0].send_signal(signal.SIGCONT)
                after = barrier('done')
                count, timing, latency = 0, [], []
                for client, (_, _, total) in zip(clients, shards, strict=True):
                    replies, *stats = map(int, client.stdout.readline().split(','))
                    if split:
                        latency.extend(int(client.stdout.readline()) for _ in range(replies))
                    if client.wait() or replies != total:
                        raise ValueError(f'checked {replies} of {total} replies')
                    count += replies
                    timing.append(stats)
                connections = requests if fresh else 0
                accepted, _, replied, errors = settled(server, (lanes + connections, lanes + requests), lanes + connections)
                assert replied - lanes == count
                row = dict(requests=count, accepted=accepted - lanes,
                           replied_connections=connections, errors=errors)
                if smoke:
                    return row
                if any(not 0 < p99 <= tail <= ns for ns, p99, tail, *_ in timing):
                    raise ValueError('invalid latency summary')
                ns, p99, tail, lag, pacer_lag, pickup = timing[0]
                if split:
                    latency.sort()
                    p99, tail = (quantile(latency, k) for k in (990, 999))
                    ns = max(start - starts[0] + t[0] for start, t in zip(starts, timing, strict=True))
                seconds = ns / 1e9
                cpu, _, _, _ = delta(after[0], before[0])
                usage = []
                for end, begin, t in zip(after[1], before[1], timing, strict=True):
                    used, _, _, _ = delta(end, begin)
                    # Charge both SMT siblings to the same physical core.
                    if isolated and not (load == 'moderate' and platform.machine() == 'x86_64'):
                        paced_cpu = (end[0][pacer] - begin[0][pacer]) / 1e9
                        used = max(paced_cpu, used - paced_cpu)
                    usage.append(used / (t[0] / 1e9))
                client_usage = max(usage)
                row.update(elapsed_ns=ns, cpu_ns_per_request=cpu * 1e9 / count, p99_ns=p99, p999_ns=tail,
                           lag99_ns=lag, pacer_lag99_ns=pacer_lag, pickup99_ns=pickup,
                           client_cpu=client_usage, rps=count / seconds,
                           upload_Bps=count * up / seconds, download_Bps=count * down / seconds,
                           accepted_per_s=connections / seconds, replied_connections_per_s=connections / seconds)
                row['valid'] = int(cpu > 0 and client_usage <= .9 and (not rate or lag <= 100_000)
                                   and on_target(load, cell, row))
                return row


def measure(args, *, repair=False):
    base = git(ROOT, 'rev-parse', 'HEAD')
    paths = ('--', 'crates', 'perf/h2-server') if args.smoke else ()
    if git(ROOT, 'status', '--porcelain', '--untracked-files=no', *paths):
        raise ValueError('protocol and runtime source packages must be committed (timing also requires the harness committed)')
    prototype = getattr(args, 'prototype', False)
    legacy = prototype or (not args.stage2_paced and not args.controls)
    candidate = revision(args.candidate) if args.candidate else None
    if candidate and (candidate[1] == base) != prototype:
        raise ValueError('--prototype uses this exact commit; a public replacement must be a different commit')
    protocols = SHIPPED if args.controls or prototype else PROTOCOLS
    arms = CONTROL_ARMS if args.controls else ARMS
    arch = platform.machine()
    trial = args.calibration_load in SPLIT_LOADS
    seconds = repair_window(args.calibration_load) if repair else args.seconds
    cells = ([STAGE2_PACED] if args.stage2_paced else
             calibration_cells(arch, args.calibration_load, repair) if args.calibration_load else
             [key for key in itertools.product(protocols, CELLS, ('closed', 'paced')) if args.only.fullmatch('/'.join(key))])
    if not cells:
        raise ValueError('no protocol cells selected')
    loads = {load for _, _, load in cells}
    width = getattr(args, 'lanes', 16)
    lead = getattr(args, 'pacer_lead_us', 25) if legacy else PACER_LEAD_US
    headroom = getattr(args, 'headroom', False) if legacy else args.controls or args.stage2_paced
    spare = None
    if trial:
        groups = core_groups()
        placements = {load: split_placement(groups, arch, load) for load in loads}
    elif legacy:
        server, client, workers, spare = placement(args.smoke, getattr(args, 'one_worker', False))
        if not args.smoke and not spare:
            raise ValueError('the closed cells need a second CPU for the client')
        placements = {load: (server, [client, spare] if headroom else [client], workers) for load in loads}
    elif headroom and not args.smoke:
        cores = physical_cores()
        placements = {load: control_placement(cores, arch, load) for load in loads}
    else:
        server, client, workers, _ = placement(args.smoke)
        placements = {load: (server, [client], workers) for load in loads}
    server, _, workers = next(iter(placements.values()))
    target = args.target_dir.resolve()
    target.mkdir(parents=True, exist_ok=True)
    metadata = dict(present=base, candidate=candidate[1] if candidate else None, toolchain=os.environ.get('BASELINE_RUST', 'stable'),
                    server_cpus=server, client_cpus={load: cpus[1] for load, cpus in placements.items()},
                    workers=workers, host=args.host, seconds=seconds, rounds=1 if args.smoke else args.rounds,
                    smoke=args.smoke, arch=arch, calibration=args.controls, lanes=(2 if args.smoke and not legacy else 4 if args.calibration_load == 'moderate' else width),
                    stage2_paced=args.stage2_paced, pacer_lead_us=lead if (headroom or legacy) and 'capacity' not in loads else 0)
    if legacy:
        metadata.update(layout=candidate_layout(prototype), mode='prototype' if prototype else 'public',
                        headroom=headroom, client_cpu=next(iter(placements.values()))[1][0], second_client_cpu=spare)
    print(json.dumps(metadata), flush=True)
    with tempfile.TemporaryDirectory(dir=target) as folder:
        built = build(candidate, base, target, Path(folder), args.smoke, **({'prototype': True} if prototype else {}), arms=arms)
        from replacement_atomic import record
        record(args.out, metadata['toolchain'], built)
        args.out.mkdir(parents=True, exist_ok=True)
        if trial:
            metadata['core_groups'] = groups
            metadata['sha256'] = {arm: hashlib.sha256(path.read_bytes()).hexdigest() for arm, path in built.items()}
        (args.out / 'protocol-build.json').write_text(json.dumps(metadata, indent=2) + '\n')
        if args.calibration_load == 'moderate':
            signal.alarm(60)
            try:
                stall = sample(built, 'present', 'h2', '64', 'moderate', placements['moderate'], False, 2,
                               headroom=True, stall=True)
            finally:
                signal.alarm(0)
            (args.out / 'client-stall.json').write_text(json.dumps(stall, indent=2) + '\n')
            if stall['valid'] or stall['lag99_ns'] < 100_000_000:
                raise ValueError('150 ms client stall escaped the launch check')
        with (args.out / 'protocol-cells.csv').open('w', newline='') as out:
            writer = csv.DictWriter(out, FIELDS)
            writer.writeheader()
            orders = list(itertools.permutations(arms))
            failures = 0
            for protocol, cell, load in cells:
                cpus = placements[load]
                if headroom and not args.smoke and (not cpus[1] or (load == 'paced' and len(cpus[1]) != 2)):
                    writer.writerow(dict(host=args.host, protocol=protocol, cell=cell, load=load, round=1,
                                         arm='present', valid=0, failure='unfit: insufficient disjoint physical cores'))
                    out.flush()
                    continue
                failed = False
                for r in range(1, (1 if args.smoke else args.rounds) + 1):
                    for arm in orders[(r - 1) % len(orders)]:
                        offered = 4 if args.smoke else request_count(protocol, cell, load, seconds)
                        info = dict(host=args.host, protocol=protocol, cell=cell, load=load, round=r, arm=arm, offered=offered)
                        signal.alarm(60)
                        try:
                            profile = dict(legacy=True, spare=spare, width=width, lead=lead) if legacy else {}
                            row = sample(built, arm, protocol, cell, load, cpus, args.smoke, seconds,
                                         headroom=headroom, **profile)
                        except (ValueError, RuntimeError, OSError) as error:
                            writer.writerow({**info, 'failure': str(error), 'valid': 0})
                            out.flush()
                            message = f'{protocol}/{cell}/{load} round {r} {arm}: {error}'
                            if not args.controls or args.smoke:
                                raise RuntimeError(message) from error
                            print(f'FAILED {message}', file=sys.stderr, flush=True)
                            failures += 1
                            failed = True
                            break
                        finally:
                            signal.alarm(0)
                        writer.writerow({**info, **row})
                        out.flush()
                        if args.smoke:
                            print(f"{protocol}/{cell}/{load} {arm}: {row['requests']} checked replies", flush=True)
                    if failed:
                        break
    if args.smoke:
        print(f'Protocol smoke passed: {len(cells)} cells, three arms, {len(cells) * len(arms) * 4} checked replies (no timing).')
    return int(failures > 0)


def summarize(root):
    metrics = ('cpu_ns_per_request', 'p99_ns', 'rps', 'p999_ns', 'upload_Bps', 'download_Bps',
               'accepted_per_s', 'replied_connections_per_s')
    cells = {}
    builds = set()
    for path in root.rglob('protocol-cells.csv'):
        build = json.loads(path.with_name('protocol-build.json').read_text())
        if build['smoke'] or build.get('calibration'):
            raise ValueError('smoke and control-only results cannot be summarized as candidate timings')
        builds.add(tuple(build[k] for k in ('present', 'candidate', 'toolchain', 'seconds', 'workers', 'arch')) + (build.get('mode', 'public'), build.get('stage2_paced', False)))
        with path.open() as f:
            for row in csv.DictReader(f):
                key = (row['protocol'], row['cell'], row['load'])
                arms = cells.setdefault(key, {}).setdefault(row['host'], {}).setdefault(row['round'], {})
                if row['arm'] in arms:
                    raise ValueError(f'duplicate {key} row for host {row["host"]}, round {row["round"]}')
                arms[row['arm']] = row
    if len(builds) != 1:
        raise ValueError('need timing artifacts with one matching revision, toolchain and workload set')
    print('Absolute medians are present/candidate/Tokio; ratios are candidate/present and candidate/Tokio.')
    print('Protocol | Cell | Load | Result | Host | ' + ' | '.join(metrics))
    print('---|' * (4 + len(metrics)) + '---')
    stage2 = next(iter(builds))[-1]
    protocols = SHIPPED if next(iter(builds))[-2] == 'prototype' else PROTOCOLS
    for key in (STAGE2_PACED,) if stage2 else itertools.product(protocols, CELLS, ('closed', 'paced')):
        protocol, cell, load = key
        label = ' | '.join(key)
        hosts = cells.get(key, {})
        combined = []
        for host, rounds in sorted(hosts.items()):
            valid = [r for r in rounds.values() if all(r.get(arm, {}).get('valid') == '1' for arm in ARMS)]
            if any(row['failure'] or row['errors'] != '0' for r in rounds.values() for row in r.values()):
                print(f'{label} | failed (see raw replies and errors) | {host} |')
                continue
            if len(valid) < (8 if stage2 else 5):
                print(f'{label} | inconclusive ({len(valid)} common rounds) | {host} |')
                continue
            medians = []
            spread, outside = False, []
            for metric in metrics:
                present, candidate, tokio = ([float(r[a][metric]) for r in valid] for a in ARMS)
                p, c, t = map(statistics.median, (present, candidate, tokio))
                medians.append((p, c, t))
                for ref, median in ((present, p), (tokio, t)):
                    q1, _, q3 = statistics.quantiles(ref, method='inclusive')
                    spread |= bool(median and q3 - q1 > .1 * median)
                if p and metric != 'p999_ns' and (c > 1.1 * p if metric.startswith(('cpu', 'p99_')) else c < .9 * p):
                    outside.append(metric)
            verdict = 'screen within bounds' if not outside else 'outside: ' + ', '.join(outside)
            if spread:
                verdict = 'inconclusive (reference spread)'
            else:
                combined.append(medians)
            if '-native' in protocol:
                verdict = 'report only; ' + verdict
            print(f'{label} | {verdict} | {host} | ' + ' | '.join(fmt(m) for m in medians))
        required = 14 if stage2 else 3
        if len(combined) < required:
            print(f'{label} | fewer than {required} valid hosts | all |')
        else:
            medians = [tuple(map(statistics.median, zip(*column))) for column in zip(*combined)]
            print(f'{label} | median of host medians, not a verdict | all | ' + ' | '.join(fmt(m) for m in medians))


def fmt(triple):
    p, c, t = triple
    return f'{p:.4g}/{c:.4g}/{t:.4g} ({c/p:.3f}/{c/t:.3f})' if p and t else 'n/a'


def timeout(*_):
    raise TimeoutError('protocol sample exceeded 60 s')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--candidate', help='committed replacement, by path or Git revision')
    parser.add_argument('--prototype', action='store_true', help='screen the opt-in candidate on this exact checkout')
    parser.add_argument('--headroom', action='store_true', help='separate historical control clients or the pacer')
    parser.add_argument('--one-worker', action='store_true', help='trade a server core for an isolated client CPU')
    parser.add_argument('--lanes', type=int, choices=(8, 16), default=16)
    parser.add_argument('--pacer-lead-us', type=int, choices=(25, 175), default=25)
    parser.add_argument('--smoke', action='store_true', help='debug build and all cells, without timing output')
    parser.add_argument('--controls', action='store_true', help='compare present, a repeat of present and Tokio only')
    parser.add_argument('--calibration-load', choices=('closed', 'paced', *SPLIT_LOADS), help='select a controls-only workload')
    parser.add_argument('--repair', action='store_true', help='longer windows for the eleven unqualified split cells')
    parser.add_argument('--stage2-paced', action='store_true', help='replay only the calibrated ARM64 WSS download placement')
    parser.add_argument('--only', type=re.compile, default=re.compile('.*'), help='match protocol/cell/load')
    parser.add_argument('--target-dir', type=Path, default=ROOT / 'target/protocols')
    parser.add_argument('--out', type=Path, default=ROOT / 'target/protocol-results')
    parser.add_argument('--host', default='local')
    parser.add_argument('--rounds', type=int, default=5)
    parser.add_argument('--seconds', type=int, choices=(1, 2), default=2)
    parser.add_argument('--summarize', type=Path, help='print a paired report from host artifact directories')
    args = parser.parse_args()
    if args.summarize:
        summarize(args.summarize)
        return
    if not (args.candidate or args.controls) or not 1 <= args.rounds <= 10 or (not args.smoke and not sys.platform.startswith('linux')):
        parser.error('provide --candidate or --controls, and 1–10 rounds; timing requires Linux')
    if args.prototype and not args.candidate:
        parser.error('--prototype requires the exact checkout revision')
    if (args.headroom or args.one_worker or args.lanes != 16 or args.pacer_lead_us != 25) and not (args.controls and args.prototype):
        parser.error('experimental placement is for prototype controls only')
    if args.prototype and (args.stage2_paced or args.calibration_load):
        parser.error('noon calibration and Stage 2 do not use the prototype harness')
    if args.controls and args.candidate and not args.prototype:
        parser.error('control calibration does not take a candidate')
    if args.calibration_load and not args.controls:
        parser.error('--calibration-load is controls-only')
    if args.calibration_load in SPLIT_LOADS and (args.smoke or args.rounds != 10 or args.seconds != 2 or args.only.pattern != '.*'):
        parser.error('split calibration requires ten rounds, default --seconds and no other selector')
    if args.repair and args.calibration_load not in SPLIT_LOADS:
        parser.error('--repair needs --controls and --calibration-load moderate or capacity')
    if args.stage2_paced and (platform.machine() != 'aarch64' or args.smoke or args.calibration_load
                              or args.only.pattern != '.*' or args.rounds != 10 or args.seconds != 2):
        parser.error('--stage2-paced needs ARM64, ten two-second rounds and no other cell selector')
    signal.signal(signal.SIGALRM, timeout)
    return measure(args, repair=args.repair)


if __name__ == '__main__':
    sys.exit(main())
