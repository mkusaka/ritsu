"""Disjoint plain CPU, stack samples, and role/syscall traces of serial sleeps."""
import argparse
import json
import os
from pathlib import Path
import resource
import shutil
import signal
import subprocess
import sys
import tempfile
import time

import baseline as b
import help_cost as help
from protocells import archive

ARMS = ('native', 'off', '1', 'ritsu', 'tokio', 'tokio-fast', 'ritsu-late', 'native-late')
TRACES = ARMS[:5]
N, TRACE_N, REPEATS = 30000, 500, 3


def prepare(tree):
    help.prepare(tree)
    probe = tree / 'perf/baseline/src/bin/probe.rs'
    cut = help.cut
    cut(probe, 'fn until_closed()', '''fn barrier_sleep(word: &str) {
    println!("{word}");
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).unwrap();
    assert_eq!(line.trim(), "go");
}

async fn attributed_sleep<F: Future<Output = ()>>(count: usize, sleep: impl Fn(Duration) -> F) {
    let delay = Duration::from_micros(std::env::var("SLEEP_AT_US").unwrap_or_else(|_| "1000".into()).parse().unwrap());
    let mut samples = Vec::with_capacity(count);
    let batch = std::time::Instant::now();
    for i in 0..count {
        if option_env!("TRACE_SLEEP_ROLES").is_some() { eprintln!("{}", format!("SLA {i}")); }
        let start = std::time::Instant::now();
        sleep(delay).await;
        samples.push(start.elapsed().as_nanos());
        if option_env!("TRACE_SLEEP_ROLES").is_some() { eprintln!("{}", format!("SLP {i}")); }
    }
    println!("{} {}", batch.elapsed().as_nanos(), samples.select_nth_unstable((count * 99).div_ceil(100) - 1).1);
}

fn until_closed()''')
    text = probe.read_text()
    for name, join in [('on_ritsu', 'runtime.block_on(task.ok().unwrap()).unwrap();'),
                       ('on_tokio', 'runtime.block_on(task).unwrap();'), ('on_proto', 'runtime.block_on(task).unwrap();')]:
        at = text.index('            "sleep-lateness" => {', text.index(f'mod {name} {{'))
        text = text[:at] + '''            "sleep-attribution" => {
                barrier_sleep("ready");
                let task = runtime.spawn(attributed_sleep(count, sleep));
                ''' + join + '''
                barrier_sleep("done");
            }
''' + text[at:]
    probe.write_text(text)
    driver = tree / 'crates/ritsu-core-proto/src/driver.rs'
    cut(driver, '        let (alarm, first) = self.timers.add(current, due, waker, || {', '''        if option_env!("TRACE_SLEEP_ROLES").is_some() { eprintln!("SLR"); }
        let (alarm, first) = self.timers.add(current, due, waker, || {''')
    cut(driver, '        self.timers.take_due(&mut scratch.wakers, end);', '''        let trace_before = scratch.wakers.len();
        self.timers.take_due(&mut scratch.wakers, end);
        if option_env!("TRACE_SLEEP_ROLES").is_some() && scratch.wakers.len() > trace_before { eprintln!("SLX"); }''')
    look = tree / 'crates/ritsu-core-proto/src/runtime/lookout.rs'
    for route in ('Waiting', 'Shorten', 'Direct'):
        old = f'            Enroll::{route} => {{' + ('}' if route == 'Waiting' else '\n')
        new = f'            Enroll::{route} => {{\n                if option_env!("TRACE_SLEEP_ROLES").is_some() {{ eprintln!("SLC {route}"); }}\n' + ('            }' if route == 'Waiting' else '')
        cut(look, old, new)
    present = tree / 'crates/ritsu/src/io/deadlines.rs'
    cut(present, '        let (expired, old, unused) = pending.place(key, next);', '''        if option_env!("TRACE_SLEEP_ROLES").is_some() { eprintln!("SLR"); }
        let (expired, old, unused) = pending.place(key, next);''')
    cut(present, '            let _ = isolated(|| wake.wake());\n        }\n    }\n\n    /// Wake everything.', '''            if option_env!("TRACE_SLEEP_ROLES").is_some() { eprintln!("SLX"); }
            let _ = isolated(|| wake.wake());
        }
    }

    /// Wake everything.''')


def mark_tokio():
    # The lockfile pins the source. Copy only that dependency, only for role traces.
    metadata = json.loads(subprocess.check_output(['cargo', f'+{b.RUST}', 'metadata', '--locked', '--format-version', '1'], cwd=b.HOME))
    manifest, = [p['manifest_path'] for p in metadata['packages'] if p['name']=='tokio' and p['version']=='1.55.0']
    vendor = (b.HOME / 'target' / 'role-tokio').resolve()
    shutil.copytree(Path(manifest).parent, vendor)
    time_rs = vendor / 'src/runtime/time/mod.rs'
    help.cut(time_rs, '                entry.set_expiration(new_tick);',
             '                eprintln!("SLR");\n                entry.set_expiration(new_tick);')
    entry = vendor / 'src/runtime/time/entry.rs'
    help.cut(entry, '        unsafe { self.inner.as_ref().state.fire(completed_state) }',
             '''        let wake = unsafe { self.inner.as_ref().state.fire(completed_state) };
        if wake.is_some() { eprintln!("SLX"); }
        wake''')
    cfg = b.HOME / '.cargo/config.toml'
    cfg.parent.mkdir(exist_ok=True)
    with cfg.open('a') as f:
        f.write('\n[patch.crates-io]\ntokio = { path = '+json.dumps(str(vendor))+' }\n')
    subprocess.run(['cargo', f'+{b.RUST}', 'update', '-p', 'tokio', '--offline'], cwd=b.HOME, check=True)


def build(out, marked):
    if marked:
        mark_tokio()
        os.environ['TRACE_SLEEP_ROLES'] = 'yes'
    for arm in ('ritsu', b.CANDIDATE):
        command = ['cargo', f'+{b.RUST}', 'build', '--locked', '--release', '--bin', 'probe']
        if arm == b.CANDIDATE:
            command += ['--features', 'proto-candidate', '--target-dir', str(b.built(arm))]
        subprocess.run(command, cwd=b.HOME, check=True)
        origin = Path(b.program('probe', arm)[-2])
        shutil.copy2(origin, out / (('marked-' if marked else 'plain-') + arm))
    os.environ.pop('TRACE_SLEEP_ROLES', None)


def snapshot(pid):
    rows = {}
    for task in Path(f'/proc/{pid}/task').iterdir():
        line = (task/'stat').read_text()
        tail = line.rsplit(')',1)[1].split()
        stats = [int(x) for x in (task/'schedstat').read_text().split()]
        switches = [int(l.split()[1]) for l in (task/'status').read_text().splitlines() if l.split(':')[0] in
                    ('voluntary_ctxt_switches', 'nonvoluntary_ctxt_switches')]
        rows[task.name] = [line.split('(',1)[1].rsplit(')',1)[0], int(tail[11]), int(tail[12]), stats[0], *switches]
    return rows


def sample(bins, out, arm, cpus, n, kind, index):
    candidate = arm not in ('ritsu', 'tokio', 'tokio-fast', 'ritsu-late')
    runtime = 'proto' if candidate else arm.split('-')[0]
    binary = bins / (('marked-' if kind == 'trace' else 'plain-') + (b.CANDIDATE if candidate else 'ritsu'))
    shell = ['taskset', '-c', help.cpu_list(cpus), str(binary), runtime, 'sleep-attribution', str(n)]
    env = {**os.environ, 'PROTO_CANDIDATE_LAYOUT': 'shared', 'SLEEP_AT_US': str(0 if arm == 'tokio-fast' else 2100 if arm.endswith('-late') else 1000)}
    key = f'{kind}-{arm}-{index}'
    if kind == 'trace':
        shell = ['strace', '-ff', '-qq', '-ttt', '-T', '-yy', '-s', '100', '-o', str(out/key), *shell]
    with subprocess.Popen(shell, env=env, text=True, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          stderr=subprocess.DEVNULL if kind == 'trace' else None) as proc:
        if proc.stdout.readline().strip() != 'ready':
            raise ValueError(f'{key}: missing ready barrier')
        # Ensure every scheduler thread has reached idle before taking both snapshots.
        time.sleep(.03)
        before = snapshot(proc.pid) if kind != 'trace' else {}
        perf = None
        if kind == 'profile':
            perf = subprocess.Popen(['perf', 'record', '-q', '-F', '1999', '-e', 'cpu-clock', '--call-graph', 'dwarf,8192',
                                     '-p', str(proc.pid), '-o', str(out/(key+'.data'))])
            time.sleep(.15)
        usage = resource.getrusage(resource.RUSAGE_CHILDREN)
        print('go', file=proc.stdin, flush=True)
        total, p99 = map(int, proc.stdout.readline().split())
        if proc.stdout.readline().strip() != 'done':
            raise ValueError(f'{key}: missing done barrier')
        after = snapshot(proc.pid) if kind != 'trace' else {}
        print('go', file=proc.stdin, flush=True)
        if proc.wait(timeout=20):
            raise ValueError(f'{key}: child exited unsuccessfully')
        used = resource.getrusage(resource.RUSAGE_CHILDREN)
        if perf:
            if perf.poll() is None:
                perf.send_signal(signal.SIGINT)
            if perf.wait(timeout=30) not in (0, -signal.SIGINT, 130):
                raise ValueError(f'{key}: perf record failed')
            with (out/(key+'.stacks')).open('w') as f:
                subprocess.run(['perf','script','-i', str(out/(key+'.data')),
                                '-F','comm,tid,event,ip,sym,dso'], stdout=f, check=True)
            (out/(key+'.data')).unlink()
        if before.keys() != after.keys():
            raise ValueError(f'{key}: thread population changed')
        threads = {t: [stats[0], *[v-w for v,w in zip(stats[1:], before[t][1:], strict=True)]] for t, stats in after.items()}
        return dict(arm=arm, kind=kind, run=index, n=n, total_ns=total, p99_ns=p99, threads=threads,
                    tick_hz=os.sysconf('SC_CLK_TCK'), user_us=(used.ru_utime-usage.ru_utime)*1e6,
                    kernel_us=(used.ru_stime-usage.ru_stime)*1e6)


def run(out):
    cpus, clients = b.processors()
    if len(cpus) != 2 or not b.physical_cpus(cpus).isdisjoint(b.physical_cpus(clients)):
        raise ValueError('need distinct server and client cores')
    (out/'placement.json').write_text(json.dumps(dict(base=help.BASE, cpus=cpus, clients=clients))+'\n')
    os.environ['CARGO_PROFILE_RELEASE_DEBUG'] = '1'
    with tempfile.TemporaryDirectory() as tmp, (out/'samples.jsonl').open('w', buffering=1) as results:
        bins = Path(tmp)
        build(bins, False)
        for kind, reps, arms, n in [('plain', REPEATS, ARMS, N), ('profile', 1, TRACES, N), ('trace', 1, TRACES, TRACE_N)]:
            if kind == 'trace':
                build(bins, True)
            for i in range(reps):
                at = (int(os.environ['HOST']) + i) % len(arms)
                for arm in arms[at:] + arms[:at]:
                    with help.period(arm):
                        print(kind, arm, i, flush=True)
                        try:
                            row = sample(bins, out, arm, cpus, n, kind, i)
                        except (OSError, ValueError, subprocess.SubprocessError) as exc:
                            print(exc, flush=True)
                            row = dict(kind=kind, arm=arm, run=i, failure=str(exc))
                        results.write(json.dumps(row)+'\n')


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--out', type=Path, required=True)
    p.add_argument('--archive', action='store_true')
    args = p.parse_args()
    if sys.platform != 'linux' or os.getenv('GITHUB_ACTIONS') != 'true':
        p.error('timing requires hosted Linux')
    out = args.out.resolve()
    if args.archive:
        return run(out)
    out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir='.') as tmp:
        tree = Path(tmp).resolve()
        archive(b.ROOT.parent, help.BASE, tree)
        for name in ('help_cost.py', 'sleep_attribution.py'):
            shutil.copy2(b.ROOT/name, tree/'perf')
        prepare(tree)
        return subprocess.run([sys.executable, 'perf/sleep_attribution.py', '--archive', '--out', out], cwd=tree).returncode


if __name__ == '__main__':
    raise SystemExit(main())
