"""Free Linux ARM64 diagnostic only. All source edits are in a disposable archive."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory
import time

import baseline as b
import defaults
from help_cost import cut, prepare
from protocells import archive
from replacement_judge import small_load_ok
from replacement_pilot import scheduler_counts
from socket_calls import counts

BASE = '8e048a9627cda9a6fe03d3b1c1785f403c721da64eae2ecac19c948fdb07264e'
ARMS = ('tokio', 'stock', 'clock', 'off', 'late', 'aligned', 'lse')
CASE, = (case for case in b.EVERY if case[0] == 'burst-5000-64')
WINDOW = 10000


def late(rt, counted):
    # Echo wakers only. Never carry a ring across an arbitrary user callback in a runtime.
    cut(rt, '    woken: Cell<Option<usize>>,', '''    woken: Cell<Option<usize>>,
    ring: Cell<Option<RingAt>>,''')
    cut(rt, '        woken: Cell::new(None),', '''        woken: Cell::new(None),
        ring: Cell::new(None),''')
    cut(rt, '            self.event_driver(own.me).deliver(&mut own.scratch);', '''
            let here = current().unwrap();
            here.woken.set(Some(0));
            self.event_driver(own.me).deliver(&mut own.scratch);
            here.woken.set(None);
            if let Some(ring) = here.ring.take() { self.ring(ring); }''')
    cut(rt, '        if let Some(ring) = self.driver.duty.wake(call) {', '''
        if let Some(ring) = self.driver.duty.wake(call) {
            if let Some(here) = current().filter(|c| c.woken.get().is_some()) {
                ''' + ('crate::gap::add(9, 1);' if counted else '') + '''
                if let Some(prior) = here.ring.replace(Some(ring)) { self.ring(prior); }
                return;
            }''')


def instrument(src, tokio, server):
    # Same probes in both engines, in a separate binary. No tracing in the timing builds.
    for root in (src, tokio):
        with (root / 'lib.rs').open('a') as f:
            f.write('''
#[doc(hidden)]
pub mod gap {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    #[derive(Debug)]
    #[repr(align(128))]
    struct Line(AtomicU64);
    static DATA: [Line; 10] = [const { Line(AtomicU64::new(0)) }; 10];
    pub fn snapshot() -> [u64; 10] { std::array::from_fn(|i| DATA[i].0.load(Relaxed)) }
    pub fn add(i: usize, n: usize) { DATA[i].0.fetch_add(n as u64, Relaxed); }
    pub fn events(n: usize) {
        add(0, 1);
        if n == 0 { add(1, 1); } else { add(2, n); }
    }
}
''')
    rt = src / 'runtime.rs'
    cut(src / 'sys/epoll.rs', '        events.extend(raw.iter().filter_map(translate));', '''
        crate::gap::events(raw.len());
        events.extend(raw.iter().filter_map(translate));''')
    cut(rt, 'if !self.search(place, &mut own.stolen) {', '''crate::gap::add(3, 1);
                if !self.search(place, &mut own.stolen) {
                    crate::gap::add(4, 1);''')
    cut(rt, 'count(Count::Moves, taken.len());\n        let mut own = self.workers[thief]', '''
        crate::gap::add(5, taken.len());
        let mut own = self.workers[thief]''')
    cut(rt, '    fn ring(&self, ring: RingAt) {', '''    fn ring(&self, ring: RingAt) {
        crate::gap::add(if ring.in_queue { 6 } else { 7 }, 1);''')
    cut(rt, 'queue: lock_counted(&self.queue, Count::Locks, Count::Contended),', '''
            queue: self.queue.try_lock().unwrap_or_else(|_| {
                crate::gap::add(8, 1); self.queue.lock().unwrap()
            }),''')
    mt = tokio / 'runtime/scheduler/multi_thread'
    cut(tokio / 'runtime/io/driver.rs', 'let mut ready_count = 0;', '''
        crate::gap::events(events.iter().count());
        let mut ready_count = 0;''')
    cut(mt / 'worker.rs', 'if !self.transition_to_searching(worker) {', '''
        if !self.transition_to_searching(worker) {
            crate::gap::add(8, 1);''')
    cut(mt / 'worker.rs', '// Start from a random worker', 'crate::gap::add(3, 1);')
    cut(mt / 'worker.rs', '        worker.handle.next_remote_task()\n', '''
        let task = worker.handle.next_remote_task();
        if task.is_none() { crate::gap::add(4, 1); }
        task
''')
    cut(mt / 'queue.rs', 'dst_stats.incr_steal_count(n as u16);', '''
        crate::gap::add(5, n as usize);
        dst_stats.incr_steal_count(n as u16);''')
    cut(mt / 'park.rs', '''PARKED_CONDVAR => self.unpark_condvar(),
            PARKED_DRIVER => driver.unpark(),''', '''PARKED_CONDVAR => { crate::gap::add(7, 1); self.unpark_condvar(); }
            PARKED_DRIVER => { crate::gap::add(6, 1); driver.unpark(); }''')
    cut(server, 'fn answer() {', '''static POLLS: AtomicU64 = AtomicU64::new(0);
thread_local! { static REPLY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
static EMPTY: AtomicU64 = AtomicU64::new(0);
async fn observed(task: impl std::future::Future<Output = ()>) {
    let mut task = std::pin::pin!(task);
    std::future::poll_fn(|cx| {
        REPLY.set(false);
        let result = task.as_mut().poll(cx);
        POLLS.fetch_add(1, Relaxed);
        if !REPLY.get() { EMPTY.fetch_add(1, Relaxed); }
        result
    }).await
}
fn answer() {
    REPLY.set(true);''')
    for start in ('tokio::spawn', 'spawner.spawn'):
        cut(server, start + '(echo(socket, payload))', start + '(observed(echo(socket, payload)))')
    cut(server, '            "quit" => break,', '''            "counts" => {
                for (tag, data) in [("t", tokio::gap::snapshot()), ("r", ritsu_core_proto::gap::snapshot())] {
                    for (i, value) in data.iter().enumerate() {
                        println!("count {tag}{i} {value}");
                    }
                }
                println!("count polls {}", POLLS.load(Relaxed));
                println!("count empty {}", EMPTY.load(Relaxed));
                println!("counted");
            }
            "quit" => break,''')


def build(tree, out, check):
    home = tree / 'perf/baseline'
    src = tree / 'crates/ritsu-core-proto/src'
    rt = src / 'runtime.rs'
    ready = src / 'readiness.rs'
    cargo = ['cargo', '+' + b.RUST]
    packages = json.loads(subprocess.check_output([*cargo, 'metadata', '--format-version=1', '--locked'], cwd=home))
    package, = [p for p in packages['packages'] if p['name'] == 'tokio']
    assert package['version'] == '1.55.0'
    tokio = tree / 'tokio-source'
    shutil.copytree(Path(package['manifest_path']).parent, tokio)
    instrumented = ['--config', f'paths=["{tokio}"]']
    original = {file: file.read_bytes() for file in [rt, ready, src / 'runtime/lookout.rs']}

    def compile_arm(arm, *extra, **env):
        options = [] if arm == 'tokio' else ['--features', 'proto-candidate']
        subprocess.run([*cargo, 'check' if check else 'build', '--release', '--locked', '--bin', 'server',
                        *options, *extra], cwd=home, check=True, env=os.environ | env)
        if not check:
            binary = tree / arm
            shutil.copy2(home / 'target/release/server', binary)
            with (out / 'binaries.txt').open('a') as f:
                print(arm, hashlib.sha256(binary.read_bytes()).hexdigest(), file=f)
                if arm in ('stock', 'lse', 'tokio'):
                    asm = subprocess.check_output(['objdump', '-d', binary], text=True)
                    for op in ('__aarch64_', 'casal', 'ldaddal', 'ldsetal', 'ldclral', 'swpal'):
                        print(op, asm.count(op), file=f)
        for file, data in original.items():
            if file.read_bytes() != data:
                file.write_bytes(data)

    compile_arm('tokio', '--bin', 'multicore_client')
    compile_arm('stock')
    prepare(tree)
    compile_arm('clock')
    late(rt, False)
    compile_arm('late')
    cut(ready, 'pub struct Readiness<W> {', '#[repr(align(128))]\npub struct Readiness<W> {')
    compile_arm('aligned')
    if not check:
        wrapper = tree / 'lse.sh'
        wrapper.write_text('''#!/bin/sh
case " $* " in *" --crate-name ritsu_core_proto "*) set -- "$@" -Ctarget-feature=+lse;; esac
exec "$@"
''')
        wrapper.chmod(0o755)
        # Changing the wrapper alone need not dirty the cached crate.
        rt.touch()
        compile_arm('lse', RUSTC_WRAPPER=str(wrapper))
    instrument(src, tokio / 'src', home / 'src/bin/server.rs')
    original.clear()
    compile_arm('counted', *instrumented)
    late(rt, True)
    compile_arm('counted-late', *instrumented)


def snapshot(pid):
    ticks = Path(f'/proc/{pid}/stat').read_text().rpartition(')')[2].split()
    threads = list(Path(f'/proc/{pid}/task').glob('*/status'))
    switches = sum(int(line.split()[-1]) for file in threads for line in file.read_text().splitlines()
                   if 'ctxt_switches:' in line)
    return dict(ns=b.cpu_time(pid), user=int(ticks[11]), kernel=int(ticks[12]), switches=switches)


def sample(tree, cpus, arm, tool, raw, case=CASE):
    name = 'clock' if arm == 'off' else arm
    if tool == 'counters':
        name = 'counted-late' if arm == 'late' else 'counted'
    cmd = ['env', 'PROTO_CANDIDATE_LAYOUT=shared']
    if arm == 'off':
        cmd.append('RITSU_HELP_PERIOD=off')
    if tool == 'sites':
        name = 'counted'
        cmd.append(f'ATOMIC_SITES={raw}')
    runtime = {'tokio': 'tokio', 'present': 'ritsu'}.get(arm.split('-')[0], 'proto')
    cmd.extend([tree / name, runtime])
    if tool == 'profile':
        cmd = ['perf', 'record', '-q', '-e', 'cycles:u', '-c', '40009', '-o', raw, '--', *cmd]
    if tool in ('pmu', 'cache'):
        events = 'cycles:u,cycles:k,instructions:u,instructions:k' if tool == 'pmu' else 'cycles,instructions,r03,r17'
        cmd = ['perf', 'stat', '-x,', '--no-big-num', '-o', raw, '-e', events, '--', *cmd]
    elif tool == 'calls':
        cmd = ['strace', '-qq', '-f', '-c', '-o', raw, *cmd]
    _, conns, size, load, mode = case
    server = defaults.Child(cpus[0], *cmd, 2, size, mode)
    client = None
    try:
        addr, _ = server.expect('listening')
        b.WARM = 500 if tool in ('time', 'counters') else 0
        client = b.load_client(cpus[1], addr[0], conns, size, load, WINDOW)
        client.expect('connected')
        server.send('noise')
        if tool == 'sites':
            time.sleep(.1)
            server.send('start')
            server.expect('started')
        client.send('go')
        client.expect('begin')

        def take():
            if tool == 'time':
                return snapshot(server.process.pid)
            return scheduler_counts(server) if tool == 'counters' else {}

        before = take()
        client.expect('end')
        after = take()
        _, lines = client.expect('done')
        if tool == 'sites':
            server.send('stop')
            server.expect('stopped')
        server.send('quit')
        if server.process.wait(timeout=15):
            raise defaults.Failure(f'{tool} server failed')
    finally:
        if client:
            client.close()
        if server.process.poll() is None:
            server.process.stdin.close()
            server.process.wait(timeout=15)
    values = {line[0]: line[1:] for line in lines}
    row = dict(replies=int(values['replies'][0]), near=float(values['arrivals'][1]), isolated=True,
               client_lag_us=float(values['lag'][3]), max_us=float(values['latency'][4]),
               p99_us=float(values['latency'][2]))
    row['per_second'] = row['replies'] * 1000 / WINDOW
    if tool == 'sites':
        row.update(sent=int(values['arrivals'][0]), latency_samples=int(values['latency'][0]))
    row['valid'] = row['replies'] == 50000 and small_load_ok(row, True)
    row.update({key: after[key] - before[key] for key in before})
    if tool == 'counters':
        prefix = 't' if arm == 'tokio' else 'r'
        assert row[prefix + '0'] > 0 and row[prefix + '2'] > 0 and row['polls'] > 0
    if tool == 'calls':
        calls = counts(raw)
        assert any(k.startswith('epoll_') for k in calls)
        row.update(syscalls=sum(v[0] for v in calls.values()), calls=calls)
    return row


def run(tree, host, out):
    server, client = b.processors()
    cpus = server[:2], client
    assert len(b.physical_cpus(cpus[0])) == 2 and b.physical_cpus(client).isdisjoint(b.physical_cpus(cpus[0]))
    assert client and b.physical_cpus(client)
    b.RELEASE = tree / 'perf/baseline/target/release'
    (out / 'receipt.json').write_text(json.dumps(dict(base=BASE, cpus=cpus, hz=os.sysconf('SC_CLK_TCK'), host=host)))
    failed = False
    with (out / 'samples.jsonl').open('w', buffering=1) as log:
        for tool in ('time', 'counters', 'pmu', 'cache', 'calls'):
            arms = ARMS if tool in ('time', 'pmu') else {
                'counters': ('stock', 'tokio', 'late'), 'cache': ('stock', 'tokio', 'aligned'),
                'calls': ('stock', 'tokio')}[tool]
            for n in range(5 if tool == 'time' else 2):
                index = (host + n) % len(arms)
                order = arms[index:] + arms[:index]
                for i, arm in enumerate(order + order[::-1] if tool == 'time' else order):
                    record = dict(tool=tool, arm=arm, n=n, repeat=i // len(arms))
                    try:
                        row = sample(tree, cpus, arm, tool, out / f'{tool}-{arm}-{n}.txt')
                    except (defaults.Failure, subprocess.SubprocessError) as error:
                        row = dict(valid=False, failure=str(error))
                    failed |= not row['valid']
                    log.write(json.dumps(record | row) + '\n')
                print(tool, n, flush=True)
    return int(failed)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--host', type=int, choices=range(1, 6))
    parser.add_argument('--out', type=Path)
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    if not args.check and not (args.host and args.out and b.LINUX and b.ARM and os.getenv('GITHUB_ACTIONS') == 'true'
                               and 'atomics' in Path('/proc/cpuinfo').read_text().split()):
        parser.error('need a hosted ARM64 Linux runner with LSE, --host and --out')
    with TemporaryDirectory(dir='.') as tmp:
        tree = Path(tmp).resolve()
        archive(b.ROOT.parent, BASE, tree)
        build(tree, args.out, args.check)
        if not args.check:
            return run(tree, args.host, args.out)


if __name__ == '__main__':
    raise SystemExit(main())
