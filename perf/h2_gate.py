#!/usr/bin/env python3
"""Run or judge the paired public HTTP server gate; no release verdict on free runners."""
import argparse
import csv
import hashlib
import itertools
import json
import math
import os
from pathlib import Path
import random
import signal
from statistics import median
import subprocess
import tempfile
import time

from h2 import ROOT, barrier, delta, process, timeout

# Cell, connections, slots per connection, repeats per slot, gap in µs.
QUICK = (
    ('small', 1, 1, 1024, 0), ('reply16k', 1, 1, 256, 0),
    ('upload', 1, 1, 32, 0), ('burst100', 1, 100, 16, 100_000),
    ('mixed', 1, 1, 512, 5000), ('duplex', 1, 1, 128, 0),
    ('churn', 1, 1, 128, 0), ('memory', 32, 16, 1, 0),
)
BUSY = (
    ('small', 64, 1, 256, 0), ('small', 1000, 1, 32, 0),
    ('small', 64, 1, 64, 5000), ('mixed', 64, 32, 32, 100_000),
    ('mixed', 64, 1, 512, 0), ('bulk', 1, 1, 1, 0),
)
ARMS = ('h1', 'h2', 'duplicate', 'compat', 'tokio', 'stock')
METRICS = ('cpu_ns', 'p99_ns', 'rps')
FIELDS = (*METRICS, 'p50_ns', 'p999_ns', 'lag99_ns', 'peer_cores', 'peer_max_core',
          'reads_per_req', 'writes_per_req', 'rss_conn', 'rss_stream', 'rss_retained',
          'private_conn', 'private_stream', 'private_retained', 'error')
EVIDENCE = ('core_replaced', 'listener_and_unchanged_h1', 'proofs_and_controls',
            'conformance_and_differential', 'security_and_isolation', 'soak_and_real_app',
            'help_at_load', 'supplemental_counts', 'owner_release_policy')


def checked_command(*cmd):
    return subprocess.check_output(cmd, cwd=ROOT, text=True).strip()


def variant(arm, scenario):
    name, conns, slots, repeats, gap = scenario
    if arm in ('h1', 'h1-base'):
        if name == 'burst100':
            conns = slots
        slots = 1
    if name == 'mixed' and slots > 1:
        # Leave one stream seat for the deliberately stalled sibling.
        assert slots < 100
    return name, conns, slots, repeats, gap


def orders(arms):
    # Same permutation family on all hosts, with mirror blocks; rotate the
    # necessarily odd final block as well.
    step = len(arms) // 2
    for i in range(7):
        start = (i // 2 + (i // 2) * step) % len(arms)
        seq = arms[start:] + arms[:start]
        yield seq[::-1] if i % 2 else seq


def cpuset(spec):
    cpus = set()
    for item in spec.split(','):
        ends = [int(n) for n in item.split('-')]
        if len(ends) > 2 or not 0 <= ends[0] <= ends[-1] < 4096:
            raise ValueError(f'invalid CPU set: {spec}')
        cpus.update(range(ends[0], ends[-1] + 1))
    return cpus


def digest(path):
    with path.open('rb') as f:
        return hashlib.file_digest(f, 'sha256').hexdigest()


def pin_pacer(pid, cpu):
    tasks = Path(f'/proc/{pid}/task')
    for _ in range(50):
        tids = [int(p.name) for p in tasks.iterdir() if (p / 'comm').read_text().strip() == 'protocol-pacer']
        if len(tids) == 1:
            break
        time.sleep(.001)
    else:
        raise RuntimeError('expected one protocol-pacer thread')
    tid = tids[0]
    os.sched_setaffinity(tid, {cpu})
    if os.sched_getaffinity(tid) != {cpu}:
        raise RuntimeError('pacer affinity did not stick')


def resident(pid):
    stats = []
    for _ in range(3):
        time.sleep(0.06)
        fields = dict(line.split(':', 1) for line in Path(f'/proc/{pid}/smaps_rollup').read_text().splitlines() if ':' in line)
        size = lambda key: int(fields[key].split()[0]) * 1024
        stats.append((size('Rss'), size('Private_Clean') + size('Private_Dirty')))
    return tuple(map(median, zip(*stats)))


def sample(binary, arm, scenario, tls, args, *, server_binary=None, settle=0):
    smoke = args.smoke
    proto = 'h1' if arm in ('h1', 'h1-base') else 'h2'
    server_arm = 'h2' if arm == 'duplicate' else 'h1' if arm == 'h1-base' else arm
    name, conns, slots, repeats, gap = variant(arm, scenario)
    if gap and args.rtt:
        gap = max(gap, 5 * args.rtt * 1000)
    if smoke:
        conns, slots, repeats = min(conns, 2), min(slots, 2), min(repeats, 2)
    server_binary = server_binary or (args.h1_baseline if arm == 'h1-base' else binary)
    with tempfile.TemporaryDirectory() as folder:
        cert = str(Path(folder) / 'peer.der') if tls else '-'
        with process(server_binary, args.server_cpus, 'server', server_arm, cert, str(args.workers)) as server:
            port = str(int(server.stdout.readline()))
            command = [binary, 'client', proto, port, cert, name, str(conns),
                       str(slots), str(repeats), str(gap), str(args.peer_workers)]
            if gap and not smoke:
                command = ['bash', '-ec', 'printf "1\\n" > /proc/self/timerslack_ns; exec "$@"', 'paced-client', *command]
            with process(command[0], args.peer_cpus, *command[1:]) as client:
                if name == 'memory':
                    data = []
                    for label in ('empty', 'idle', 'held', 'drained'):
                        if client.stdout.readline().strip() != label:
                            raise RuntimeError('missing ' + label)
                        if not smoke:
                            if settle and label in ('idle', 'drained'):
                                time.sleep(settle)
                            data.append(resident(server.pid))
                        print('go', file=client.stdin, flush=True)
                    row = {}
                    if not smoke:
                        for tag, (empty, idle, active, drained) in zip(('rss', 'private'), zip(*data)):
                            row.update({f'{tag}_conn': (idle - empty) / conns,
                                        f'{tag}_stream': (active - idle) / (conns * slots),
                                        f'{tag}_retained': (drained - idle) / conns})
                else:
                    pin = (lambda pid: pin_pacer(pid, args.pacer_cpu)) if gap and not smoke else None
                    before = barrier(client, 'ready', server, smoke, on_ready=pin)
                    after = barrier(client, 'done', server, smoke)
                    n, elapsed, p50, p99, p999, lag = map(int, client.stdout.readline().split(','))
                    if n != conns * slots * repeats or not (elapsed > 0 and 0 < p50 <= p99 <= p999 and lag >= 0):
                        raise RuntimeError(f'invalid completion count or timing: {n}, {elapsed}, {p99}, {lag}')
                    row = {}
                    if not smoke:
                        cpu, reads, writes, _ = delta(after[0], before[0])
                        peer_cpu, _, _, busiest = delta(after[1], before[1])
                        seconds = elapsed / 1e9
                        row.update(zip(METRICS, (cpu * 1e9 / n, p99, n / seconds)))
                        row.update(p50_ns=p50, p999_ns=p999, lag99_ns=lag,
                                   peer_cores=peer_cpu / seconds, peer_max_core=busiest / seconds,
                                   reads_per_req=reads / n, writes_per_req=writes / n)
                        if cpu <= 0 or min(peer_cpu, reads, writes) < 0:
                            row['error'] = 'bad counters'
                        elif busiest >= 0.8 * seconds:
                            row['error'] = 'peer CPU'
                        elif gap and lag > 500_000:
                            row['error'] = 'peer launch lag'
                        elif gap and n / seconds < conns * slots * 1e6 / gap * .97:
                            # A last burst can complete before the nominal end of the final gap.
                            row['error'] = 'offered rate missed'
                if client.wait() or server.poll() is not None:
                    raise RuntimeError('peer or listener failed')
    return row


def run(args):
    if bool(args.server_cpus) != bool(args.peer_cpus) or (not args.smoke and not args.server_cpus):
        raise SystemExit('provide both CPU sets for measurement')
    if args.server_cpus:
        server, peer = cpuset(args.server_cpus), cpuset(args.peer_cpus)
        if server & peer or len(server) < args.workers or len(peer) < args.peer_workers:
            raise SystemExit('provide disjoint CPU sets large enough for the requested workers')
        if not args.smoke and (args.pacer_cpu is None or args.pacer_cpu in server | peer):
            raise SystemExit('provide a spare --pacer-cpu outside the worker CPU sets')
    if args.tier == 'rehearsal' and (args.workers != 1 or args.rtt != 0 or args.h1_baseline):
        raise SystemExit('rehearsal uses 1 server worker, 0 ms added RTT and same-tree arms only')
    if args.tier == 'dedicated' and not (args.h1_baseline and args.h1_revision and args.workers in (1, 8, 12)):
        raise SystemExit('dedicated run requires 1/8/12 workers and an unchanged H1 binary/revision')
    # Do not let unrelated tracked source edits masquerade as the measured commit.
    if subprocess.run(['git', 'diff', '--quiet', 'HEAD', '--', 'crates', 'Cargo.toml', 'Cargo.lock'], cwd=ROOT).returncode:
        raise SystemExit('production sources differ from HEAD')
    compiler = os.environ.get('BASELINE_RUST', 'stable')
    if compiler != 'stable' and not all(p.isdecimal() for p in compiler.split('.')):
        raise SystemExit('use official stable Rust')
    target = Path(os.environ.get('CARGO_TARGET_DIR', ROOT / 'target')).resolve()
    release = args.release or not args.smoke
    binary = args.smoke_binary
    if not (binary and args.smoke):
        if binary:
            raise SystemExit('--smoke-binary cannot provide measurement binaries')
        subprocess.run(['cargo', '+' + compiler, 'build', '--locked', '--manifest-path', ROOT / 'perf/h2-gate/Cargo.toml',
                        '--bin', 'h2gate', '--target-dir', target, *(['--release'] if release else [])], check=True)
        binary = target / ('release' if release else 'debug') / 'h2gate'
    args.output.mkdir(parents=True, exist_ok=True)
    revision = checked_command('git', 'rev-parse', 'HEAD')
    if not args.smoke:
        arch = os.uname().machine
        cpu_models = sorted(set(line.split(':', 1)[-1].strip() for line in Path('/proc/cpuinfo').read_text().splitlines()
                                if line.startswith(('Model name', 'model name', 'CPU part'))))
        args.output.joinpath('host.json').write_text(json.dumps(dict(
            revision=revision, fixture=args.fixture or revision, host=args.host or os.uname().nodename,
            arch=arch, cpus=cpu_models, compiler=checked_command('rustc', '+' + compiler, '-V'),
            binary=digest(binary), h1_binary=digest(args.h1_baseline) if args.h1_baseline else None,
            h1_revision=args.h1_revision, workers=args.workers, rtt=args.rtt, tier=args.tier,
            server_cpus=args.server_cpus, peer_cpus=args.peer_cpus, pacer_cpu=args.pacer_cpu,
            page=os.sysconf('SC_PAGE_SIZE')), indent=2) + '\n')
    signal.signal(signal.SIGALRM, timeout)
    cells = QUICK + (BUSY if args.tier == 'dedicated' else ())
    if args.cells:
        cells = tuple(s for s in cells if s[0] in args.cells)
    arms = ARMS + (('h1-base',) if args.h1_baseline else ())
    with args.output.joinpath('samples.csv').open('w', newline='') as out:
        writer = csv.DictWriter(out, ('cell', 'tls', 'round', 'arm', *FIELDS))
        writer.writeheader()
        for scenario, tls in itertools.product(cells, (0, 1)):
            name = scenario[0]
            tag = name + (':' + ':'.join(map(str, scenario[1:])) if scenario in BUSY else '')
            sequence = arms + (('plant',) if name == 'small' and scenario in QUICK else ())
            for i, order in enumerate(itertools.islice(orders(sequence), 1 if args.smoke else 7), 1):
                for arm in order:
                    signal.alarm(120)
                    try:
                        row = sample(binary, arm, scenario, tls, args)
                    except (RuntimeError, OSError, ValueError) as e:
                        if args.smoke:
                            raise RuntimeError(f'{tag} tls={tls} {arm}') from e
                        row = {'error': str(e)}
                    finally:
                        signal.alarm(0)
                    if row.get('error'):
                        print(f'void {tag} tls={tls} round={i} {arm}: {row["error"]}', flush=True)
                    writer.writerow(dict(cell=tag, tls=tls, round=i, arm=arm, **row))
                    out.flush()
    if args.smoke:
        print('public HTTP listener fixture smoke completed')


def blocks(file):
    cases = {}
    with file.open(newline='') as f:
        for row in csv.DictReader(f):
            label = (row['cell'], int(row['tls']))
            key = (int(row['round']), row['arm'])
            if key in cases.setdefault(label, {}):
                raise ValueError(f'duplicate sample: {file} {label} {key}')
            cases[label][key] = row
    return cases


def paired(rows, metric, arm, ref, *, positive=True):
    ratios = []
    for i in range(1, 8):
        a, b = rows.get((i, arm), {}), rows.get((i, ref), {})
        if a.get('error', True) or b.get('error', True):
            return None
        x, y = float(a[metric]), float(b[metric])
        if not (math.isfinite(x) and math.isfinite(y)) or (positive and min(x, y) <= 0):
            return None
        ratios.append(x / y if positive else x - y * 1.10)
    return median(ratios)


def interval(values):
    # Resample host-level paired medians, never pool requests across runners.
    rng = random.Random(0)
    draws = sorted(median(rng.choices(values, k=len(values))) for _ in range(2000))
    return median(values), draws[50], draws[1949]


def limit(lo, hi, bound, *, higher=False):
    """Classify an interval relative to an inclusive acceptance limit."""
    if higher:
        return limit(-hi, -lo, -bound)
    if lo > bound:
        return 'miss'
    return 'pass' if hi <= bound else 'uncertain'


def both_arches(wins):
    return any(all(((arch, *key[1:]), label, metric, ref) in wins
                   for arch, ref in itertools.product(('x86_64', 'aarch64'), ('compat', 'tokio')))
               for key, label, metric, _ in wins)


def evidence(path, revision):
    proof = json.loads(path.read_text())
    if proof.get('revision') != revision or any(not isinstance(proof.get(k), str) or not proof[k].strip() for k in EVIDENCE):
        raise ValueError('release evidence must cite every prerequisite for this exact revision')


def judge(args):
    grouped = {}
    seen = set()
    for file in args.samples:
        host = json.loads(file.with_name('host.json').read_text())
        key = (host['arch'], host['workers'], host['rtt'])
        identity = (*key, host['host'])
        if identity in seen or host['tier'] != args.tier:
            raise ValueError('duplicate host or incorrect tier')
        seen.add(identity)
        grouped.setdefault(key, []).append((host, blocks(file)))
    meta = [host for hosts in grouped.values() for host, _ in hosts]
    if any(len({h[k] for h in meta}) != 1 for k in ('revision', 'fixture', 'compiler', 'h1_revision')):
        raise ValueError('mixed revisions, fixtures, compiler or H1 baseline')
    print(f'Tested production revision {meta[0]["revision"]}; fixture {meta[0]["fixture"]}; {meta[0]["compiler"]}')
    dedicated = args.tier == 'dedicated'
    if dedicated:
        if not args.evidence or not meta[0]['h1_revision'] or meta[0]['revision'] != meta[0]['fixture']:
            raise ValueError('dedicated judgment needs exact-candidate fixtures, an H1 baseline and release evidence')
        evidence(args.evidence, meta[0]['revision'])
    expected = set(itertools.product(('x86_64', 'aarch64'), (1, 8, 12) if dedicated else (1,), (0, 20) if dedicated else (0,)))
    complete = expected == set(grouped) and all(len(grouped[k]) >= 3 for k in expected)
    failures, missing, wins, possible = [], [], set(), set()
    for key, hosts in sorted(grouped.items()):
        print(f'{key}: ' + ', '.join(f'{h["host"]} {"/".join(h["cpus"])}' for h, _ in hosts))
        for label in sorted(set().union(*(set(cases) for _, cases in hosts))):
            case = f'{key} {label}'
            cell, _ = label
            metrics = ('rss_conn', 'rss_stream', 'private_conn', 'private_stream') if cell == 'memory' else METRICS
            comparisons = [('h2', r) for r in ('h1', 'compat', 'tokio', 'stock')]
            if cell != 'memory':
                comparisons.append(('duplicate', 'h2'))
            if dedicated and cell != 'memory':
                comparisons.append(('h1', 'h1-base'))
            for metric in metrics:
                controls = []
                if cell != 'memory':
                    controls = [all((r := paired(cases.get(label, {}), m, 'duplicate', 'h2')) is not None and .97 <= r <= 1.03
                                    for m in METRICS[:2]) for _, cases in hosts]
                for arm, ref in comparisons:
                    values = [paired(cases.get(label, {}), metric, arm, ref) for _, cases in hosts]
                    valid = [v for v in values if v is not None]
                    primary = cell.startswith(('small:', 'mixed:')) and key[1] in (8, 12)
                    gated = dedicated and (ref == 'h1-base' or (ref in ('compat', 'tokio') and (cell == 'memory' or primary)))
                    if not valid:
                        print(f'{case} {arm}/{ref} {metric}: no complete pairs')
                        if gated:
                            missing.append(f'{case} {arm}/{ref} {metric}')
                        continue
                    point, lo, hi = interval(valid)
                    print(f'{case} {arm}/{ref} {metric}: {point:.3f} [{lo:.3f}, {hi:.3f}] {len(valid)}/{len(hosts)} complete; duplicate within limit {sum(controls)}/{len(controls)}')
                    if not gated:
                        continue
                    name = f'{case} {arm}/{ref} {metric}'
                    if len(valid) != len(hosts) or (controls and not all(controls)):
                        missing.append(name)
                        continue
                    if cell == 'memory':
                        page = min(h['page'] for h, _ in hosts)
                        excess = [paired(rows[label], metric, arm, ref, positive=False) for _, rows in hosts]
                        disposition = limit(*interval(excess)[1:], page)
                    elif metric == 'rps':
                        disposition = limit(lo, hi, .97, higher=True)
                    else:
                        disposition = limit(lo, hi, 1.03)
                    if disposition == 'miss':
                        failures.append(name)
                    elif disposition == 'uncertain':
                        missing.append(name)
                    elif primary and ref in ('compat', 'tokio') and metric in ('cpu_ns', 'rps'):
                        win = limit(lo, hi, .90 if metric == 'cpu_ns' else 1.10, higher=metric == 'rps')
                        if win != 'miss':
                            possible.add((key, label, metric, ref))
                        if win == 'pass':
                            wins.add((key, label, metric, ref))
            if cell == 'small':
                losses = [[paired(rows.get(label, {}), m, 'plant', 'h2') for m in METRICS[:2]] for _, rows in hosts]
                detected = sum(all(v is not None and v > 1.03 for v in pair) for pair in losses)
                print(f'{case} planted CPU/p99 losses: {losses}; detected on {detected}/{len(hosts)} hosts')
                if detected < 2:
                    missing.append(f'{case} planted loss')
        required_cells = {(n, tls) for n, *_ in QUICK for tls in (0, 1)}
        if dedicated:
            required_cells |= {(s[0] + ':' + ':'.join(map(str, s[1:])), tls) for s in BUSY for tls in (0, 1)}
        if any(not required_cells.issubset(cases) for _, cases in hosts):
            complete = False
    if not dedicated:
        print(f'REHEARSAL ONLY — no adoption verdict; host coverage={complete}; missing loss checks={len(missing)}')
        return 0
    if failures:
        print('NOT QUALIFIED:', *failures, sep='\n')
        return 1
    win = both_arches(wins)
    if not complete or missing or (not win and both_arches(possible)):
        print('INCONCLUSIVE (missing or crossing a required bound):', *missing, sep='\n')
        return 2
    if not win:
        print('NOT QUALIFIED: no numeric win; unique-bound alternative needs owner review')
        return 1
    print(f'QUALIFIED by the numeric gate and supplied attestations: {meta[0]["revision"]}; no promotion performed')
    return 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest='command', required=True)
    measure = sub.add_parser('run')
    measure.add_argument('--smoke', action='store_true')
    measure.add_argument('--smoke-binary', type=Path, help='use the integration test binary with --smoke')
    measure.add_argument('--release', action='store_true', help='reuse the release build for smoke')
    measure.add_argument('--host')
    measure.add_argument('--fixture')
    measure.add_argument('--output', type=Path, required=True)
    measure.add_argument('--tier', choices=('rehearsal', 'dedicated'), default='rehearsal')
    measure.add_argument('--workers', type=int, default=1)
    measure.add_argument('--peer-workers', type=int, default=2)
    measure.add_argument('--rtt', type=int, choices=(0, 20), default=0, help='externally verified RTT on dedicated hosts')
    measure.add_argument('--server-cpus')
    measure.add_argument('--peer-cpus')
    measure.add_argument('--pacer-cpu', type=int)
    measure.add_argument('--cells', nargs='+', choices=sorted({s[0] for s in QUICK + BUSY}))
    measure.add_argument('--h1-baseline', type=Path)
    measure.add_argument('--h1-revision')
    read = sub.add_parser('judge')
    read.add_argument('--tier', choices=('rehearsal', 'dedicated'), default='rehearsal')
    read.add_argument('--evidence', type=Path)
    read.add_argument('samples', type=Path, nargs='+')
    args = parser.parse_args()
    if args.command == 'judge':
        try:
            return judge(args)
        except (KeyError, OSError, ValueError) as e:
            parser.error(str(e))
    run(args)
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
