"""Paired protocol replacement cells. Only --smoke is intended for local use."""
import argparse
from contextlib import ExitStack
import csv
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
    if not prototype and 'candidate' in arms:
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


def sample(built, arm, protocol, cell, load, cpus, smoke, seconds, *, serial=False, headroom=False, width=16, lead=25):
    up, down, offered = CELLS[cell]
    fresh = cell == 'fresh'
    lanes = 1 if serial else 2 if smoke else width
    requests = 4 if smoke else offered * seconds
    rate = (100 if smoke else offered) if load == 'paced' else 0
    server_cpu, client_cpu, workers, second = cpus
    # Without pauses one CPU of the client is the limit, except where it mostly sends.
    split = headroom and not rate and not smoke
    isolated = headroom and rate and not smoke
    threads = 2 if load == 'closed' and cell != 'upload' and not serial and not split else 1
    if threads == 2 and not smoke:
        client_cpu += ',' + second
    shards = [(client_cpu, lanes, requests)]
    if split:
        shards = [(client_cpu, (lanes + 1) // 2, (requests + 1) // 2), (second, lanes // 2, requests // 2)]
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
                    flags = [str(split).lower(), str(lead if isolated else 0)]
                    command = (client_binary, 'client', server_protocol, str(up), str(down), cert, port,
                               str(concurrency), str(total), str(rate), str(fresh).lower(), str(smoke).lower(), str(threads), *flags)
                    if rate and not smoke:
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
                            os.sched_setaffinity(int(pacer), {int(second)})
                            if os.sched_getaffinity(int(pacer)) != {int(second)}:
                                raise ValueError('pacer affinity did not stick')
                    counts = None if smoke else (snapshot(server), [snapshot(client) for client in clients])
                    for client in clients:
                        if label == 'ready':
                            starts.append(time.monotonic_ns())
                        print('go', file=client.stdin, flush=True)
                    return counts

                before = barrier('ready')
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
                    used, _, _, busiest = delta(end, begin)
                    if isolated:
                        paced_cpu = (end[0][pacer] - begin[0][pacer]) / 1e9
                        busiest = max(paced_cpu, used - paced_cpu)
                    usage.append(max(used / (2 if isolated else threads), busiest) / (t[0] / 1e9))
                client_usage = max(usage)
                row.update(elapsed_ns=ns, cpu_ns_per_request=cpu * 1e9 / count, p99_ns=p99, p999_ns=tail,
                           lag99_ns=lag, pacer_lag99_ns=pacer_lag, pickup99_ns=pickup,
                           client_cpu=client_usage, rps=count / seconds,
                           upload_Bps=count * up / seconds, download_Bps=count * down / seconds,
                           accepted_per_s=connections / seconds, replied_connections_per_s=connections / seconds,
                           valid=int(cpu > 0 and client_usage <= .9 and (rate == 0 or lag <= 100_000)))
                return row


def measure(args):
    base = git(ROOT, 'rev-parse', 'HEAD')
    paths = ('--', 'crates', 'perf/h2-server') if args.smoke else ()
    if git(ROOT, 'status', '--porcelain', '--untracked-files=no', *paths):
        raise ValueError('protocol and runtime source packages must be committed (timing also requires the harness committed)')
    candidate = None if args.controls else revision(args.candidate)
    if candidate and (candidate[1] == base) != args.prototype:
        raise ValueError('--prototype uses this exact commit; the public replacement must be a different commit')
    protocols = SHIPPED if args.prototype or args.controls else PROTOCOLS
    arms = CONTROL_ARMS if args.controls else ARMS
    cells = [key for key in itertools.product(protocols, CELLS, ('closed', 'paced'))
             if args.only.fullmatch('/'.join(key))]
    if not cells:
        raise ValueError('no protocol cells selected')
    cpus = placement(args.smoke, args.one_worker)
    if not args.smoke and not cpus[3]:
        raise ValueError('the closed cells need a second CPU for the client')
    target = args.target_dir.resolve()
    target.mkdir(parents=True, exist_ok=True)
    metadata = dict(present=base, candidate=candidate[1] if candidate else None, toolchain=os.environ.get('BASELINE_RUST', 'stable'),
                    server_cpus=cpus[0], client_cpu=cpus[1], second_client_cpu=cpus[3], workers=cpus[2], host=args.host, seconds=args.seconds,
                    rounds=1 if args.smoke else args.rounds, smoke=args.smoke, arch=platform.machine(),
                    layout=candidate_layout(args.prototype), mode='prototype' if args.prototype else 'public',
                    calibration=args.controls, headroom=args.headroom, lanes=args.lanes, pacer_lead_us=args.pacer_lead_us)
    print(json.dumps(metadata), flush=True)
    with tempfile.TemporaryDirectory(dir=target) as folder:
        built = build(candidate, base, target, Path(folder), args.smoke, prototype=args.prototype, arms=arms)
        from replacement_atomic import record
        record(args.out, metadata['toolchain'], built)
        args.out.mkdir(parents=True, exist_ok=True)
        (args.out / 'protocol-build.json').write_text(json.dumps(metadata, indent=2) + '\n')
        with (args.out / 'protocol-cells.csv').open('w', newline='') as out:
            writer = csv.DictWriter(out, FIELDS)
            writer.writeheader()
            orders = list(itertools.permutations(arms))
            for protocol, cell, load in cells:
                for r in range(1, (1 if args.smoke else args.rounds) + 1):
                    for arm in orders[(r - 1) % len(orders)]:
                        offered = 4 if args.smoke else CELLS[cell][2] * args.seconds
                        info = dict(host=args.host, protocol=protocol, cell=cell, load=load, round=r, arm=arm, offered=offered)
                        signal.alarm(60)
                        try:
                            row = sample(built, arm, protocol, cell, load, cpus, args.smoke, args.seconds,
                                         headroom=args.headroom, width=args.lanes, lead=args.pacer_lead_us)
                        except (ValueError, RuntimeError, OSError) as error:
                            writer.writerow({**info, 'failure': str(error), 'valid': 0})
                            raise RuntimeError(f'{protocol}/{cell}/{load} round {r} {arm}: {error}') from error
                        finally:
                            signal.alarm(0)
                        writer.writerow({**info, **row})
                        out.flush()
                        if args.smoke:
                            print(f"{protocol}/{cell}/{load} {arm}: {row['requests']} checked replies", flush=True)
    if args.smoke:
        print(f'Protocol smoke passed: {len(cells)} cells, three arms, {len(cells) * len(arms) * 4} checked replies (no timing).')


def summarize(root):
    metrics = ('cpu_ns_per_request', 'p99_ns', 'rps', 'p999_ns', 'upload_Bps', 'download_Bps',
               'accepted_per_s', 'replied_connections_per_s')
    cells = {}
    builds = set()
    for path in root.rglob('protocol-cells.csv'):
        build = json.loads(path.with_name('protocol-build.json').read_text())
        if build['smoke'] or build.get('calibration'):
            raise ValueError('smoke and control-only results cannot be summarized as candidate timings')
        builds.add(tuple(build[k] for k in ('present', 'candidate', 'toolchain', 'seconds', 'workers', 'arch')) + (build.get('mode', 'public'),))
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
    protocols = SHIPPED if next(iter(builds))[-1] == 'prototype' else PROTOCOLS
    for key in itertools.product(protocols, CELLS, ('closed', 'paced')):
        protocol, cell, load = key
        label = ' | '.join(key)
        hosts = cells.get(key, {})
        combined = []
        for host, rounds in sorted(hosts.items()):
            valid = [r for r in rounds.values() if all(r.get(arm, {}).get('valid') == '1' for arm in ARMS)]
            if any(row['failure'] or row['errors'] != '0' for r in rounds.values() for row in r.values()):
                print(f'{label} | failed (see raw replies and errors) | {host} |')
                continue
            if len(valid) < 5:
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
        if len(combined) < 3:
            print(f'{label} | fewer than 3 valid hosts | all |')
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
    parser.add_argument('--smoke', action='store_true', help='debug build and all cells, without timing output')
    parser.add_argument('--controls', action='store_true', help='compare present, a repeat of present and Tokio only')
    parser.add_argument('--headroom', action='store_true', help='pin paced clients or split closed clients onto two CPUs')
    parser.add_argument('--one-worker', action='store_true', help='trade a server core for an isolated client CPU')
    parser.add_argument('--lanes', type=int, choices=(8, 16), default=16)
    parser.add_argument('--pacer-lead-us', type=int, choices=(25, 175), default=25)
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
    if args.controls and (args.candidate or args.prototype):
        parser.error('control calibration does not take a candidate')
    if (args.headroom or args.one_worker or args.lanes != 16 or args.pacer_lead_us != 25) and not args.controls:
        parser.error('experimental client placement is controls-only')
    signal.signal(signal.SIGALRM, timeout)
    measure(args)


if __name__ == '__main__':
    main()
