"""Untimed preparation, or a free-host help/cost sweep of the pinned base."""
import argparse
from contextlib import contextmanager
import json
from pathlib import Path
import os
import resource
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory
import time

import baseline as b
import protocells as h
from swap_checks import help_sample

BASE = 'f5245e3f5ad7551d2b505733c55dace5c0038be0666472c1e35fa9e6b697c8cf'
PERIODS = ('native', '1', '3', '5', '10', '20', 'off')
ARMS = (*PERIODS, 'ritsu', 'ritsu@again', 'tokio', 'tokio@again')
ECHO = [case for case in b.EVERY if case[0] in ('single-5000-64', 'burst-5000-64')]
ECHO.append(('single-1000', 64, b.SMALL, '=1000', 'plain'))
WINDOW, SLEEPS, BLOCKS, ROUNDS = 2000, 600, 40, 10


def cut(file, old, new):
    text = file.read_text()
    if text.count(old) != 1:
        raise ValueError(f'{file.name}: missing or ambiguous anchor: {old[:80]}')
    file.write_text(text.replace(old, new, 1))


def prepare(tree):
    """Only the disposable archive gets a process-level clock setting."""
    rt = tree / 'crates/ritsu-core-proto/src/runtime.rs'
    field = '    /// A sleeper wakes up now and then to look for stuck workers.\n    watch: Option<Duration>,\n'
    cut(rt, field, field + '    trial_period: Option<Duration>,\n')
    cut(rt, '            watch: self.watch,', '''            watch: self.watch,
            trial_period: std::env::var("RITSU_HELP_PERIOD").ok().map(|value| match value.as_str() {
                "off" => Duration::ZERO,
                "1" | "3" | "5" | "10" | "20" => Duration::from_millis(value.parse().unwrap()),
                _ => panic!("invalid help sweep period"),
            }),''')
    cut(rt, '        own.patrol = later(now, watch);', '''        let watch = self.trial_period.unwrap_or(watch);
        own.patrol = later(now, if watch.is_zero() { Duration::from_secs(3600) } else { watch });
        if watch.is_zero() { return false; }''')
    cut(rt.with_suffix('') / 'lookout.rs', 'let interval = Duration::from_micros(cadence.micros());',
        '''let interval = match self.trial_period {
                None => Duration::from_micros(cadence.micros()),
                Some(period) if period.is_zero() => Duration::from_secs(3600),
                Some(period) => period,
            };''')
    probe = tree / 'perf/baseline/src/bin/probe.rs'
    cut(probe, '''    let mut latest = Duration::ZERO;
    for _ in 0..count {
        let due = std::time::Instant::now() + delay;
        sleep(delay).await;
        latest = latest.max(std::time::Instant::now().saturating_duration_since(due));
    }
    println!("{}", latest.as_nanos());''', '''    let mut samples = Vec::with_capacity(count);
    for _ in 0..count {
        let start = std::time::Instant::now();
        sleep(delay).await;
        samples.push(start.elapsed().as_nanos());
    }
    println!("{}", samples.select_nth_unstable((count * 99).div_ceil(100) - 1).1);''')


@contextmanager
def period(arm):
    if 'RITSU_HELP_PERIOD' in os.environ:
        raise ValueError('unset RITSU_HELP_PERIOD before a sweep')
    try:
        if arm in PERIODS[1:]:
            os.environ['RITSU_HELP_PERIOD'] = arm
        yield
    finally:
        os.environ.pop('RITSU_HELP_PERIOD', None)


def sleep_sample(command, cpus):
    costs = []
    for n in (100, SLEEPS):
        start = resource.getrusage(resource.RUSAGE_CHILDREN)
        p99 = int(subprocess.check_output(['taskset', '-c', cpu_list(cpus), *command,
                                           'sleep-lateness', str(n)], text=True, timeout=60))
        stop = resource.getrusage(resource.RUSAGE_CHILDREN)
        costs.append(sum(stop[:2]) - sum(start[:2]))
    cpu = (costs[1] - costs[0]) * 1e6 / (SLEEPS - 100)
    return dict(cpu_us=cpu, p99_us=p99 / 1000, valid=cpu > 0)


def cpu_list(cpus):
    return ','.join(map(str, cpus))


def run(out, host):
    b.PACED_WINDOW = WINDOW
    server, client = b.processors()
    server = server[:2]
    if len(server) != 2 or not client or not b.physical_cpus(server).isdisjoint(b.physical_cpus(client)):
        raise SystemExit('need two server CPUs and a separate physical client core')
    (out / 'receipt.json').write_text(json.dumps(dict(base=BASE, host=host, server=server, client=client,
        timer_slack_ns=int(Path('/proc/self/timerslack_ns').read_text()),
        idle_states={n: [p.read_text().strip() for p in sorted(Path(f'/sys/devices/system/cpu/cpu{n}/cpuidle').glob('state*/name'))]
                     for n in server})) + '\n')
    b.build()
    b.build_prototypes((b.CANDIDATE,))
    pdir = Path('target/help-http')
    pdir.mkdir(parents=True, exist_ok=True)
    binaries = h.build((b.ROOT.parent, BASE), BASE, pdir.resolve(), pdir, False, prototype=True)
    quota = Path(os.environ['BASELINE_SERVER_CGROUP'])
    if (quota / 'cpu.max').read_text().strip() != '50000 100000':
        raise SystemExit('wrong half-CPU quota')
    raw = out / 'held'
    raw.mkdir()
    failures = 0
    with (out / 'samples.jsonl').open('w', buffering=1) as records:
        def record(cell, arm, n, sample):
            nonlocal failures
            try:
                row = sample()
            except (ValueError, RuntimeError, subprocess.SubprocessError, b.defaults.Failure) as error:
                failures += 1
                print(cell, arm, n, error, flush=True)
                row = dict(valid=False, failure=str(error))
            records.write(json.dumps(dict(cell=cell, arm=arm, round=n, **row)) + '\n')

        for n in range(ROUNDS):
            at = (host + n) % len(ARMS)
            for arm in ARMS[at:] + ARMS[:at]:
                native = b.CANDIDATE if arm in PERIODS else arm.split('@')[0]
                probe = b.program('probe', native)
                with period(arm):
                    for case in ECHO:
                        def echo():
                            row = b.socket_sample(case, native, (server, client))
                            burst = case[0].startswith('burst')
                            row['valid'] = (row['replies'] == int(case[3].removeprefix('=').removeprefix('burst-')) * WINDOW // 1000
                                            and row['client_lag_us'] <= 100 and (row['near'] >= .75 if burst else row['near'] <= .05))
                            return row
                        record(case[0], arm, n, echo)
                    record('sleep', arm, n, lambda: sleep_sample(probe, server))
                    def http():
                        label = dict(ritsu='present', tokio='tokio').get(native, 'candidate')
                        row = h.sample(binaries, label, 'h1', '64', 'closed', (cpu_list(server), str(client[0]), 2, None),
                                       False, 2, serial=True)
                        return dict(row, cpu_us=row['cpu_ns_per_request'] / 1000, p99_us=row['p99_ns'] / 1000)
                    record('http1', arm, n, http)
                    for mode, cpus, group in [('two', server, None), ('one', server[:1], None), ('half', server[:1], quota)]:
                        def held():
                            path = raw / f'{mode}-{arm}-{n}.txt'
                            row = help_sample(probe, None, cpus, 2, BLOCKS, path, group)
                            row['valid'] = not row['lost'] and (group is None or row['throttled_us'] > 0)
                            return row
                        record('held-' + mode, arm, n, held)
            print(f'completed round {n + 1}/{ROUNDS} at {time.time():.0f}', flush=True)
    return int(failures != 0)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--out', type=Path, required=True)
    parser.add_argument('--host', type=int, choices=range(1, 6), required=True)
    parser.add_argument('--archive', action='store_true', help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.archive:
        return run(args.out, args.host)
    if os.getenv('GITHUB_ACTIONS') != 'true' or sys.platform != 'linux':
        parser.error('timing requires hosted Linux')
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(dir='.') as path:
        tree = Path(path).resolve()
        h.archive(b.ROOT.parent, BASE, tree)
        for name in ('help_cost.py', 'protocells.py'):
            shutil.copy2(b.ROOT / name, tree / 'perf')
        prepare(tree)
        return subprocess.run([sys.executable, 'perf/help_cost.py', '--archive', '--host', str(args.host), '--out', out], cwd=tree).returncode


if __name__ == '__main__':
    raise SystemExit(main())
