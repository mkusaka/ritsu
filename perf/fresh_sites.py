"""Diagnostic-only Rust site counts, futex caller stacks and separate Linux syscall timelines."""
import argparse
import bisect
from collections import Counter, defaultdict
import csv
import importlib.util
import json
import os
from pathlib import Path
import re
import shutil
import statistics
import subprocess
import tempfile

import baseline as b
import protocells as p
from defaults import Failure
from fresh_lifecycle import ARMS, CARGO, build, prepare
from fresh_spawn_trial import settings, task_names
from help_cost import cut
from quota_trace import Trace
from stage2_attribution import order

BURST = '46a7227d156c8ed809c30f3f59386b8b72a2ce9e4a2f4a9d23ac868916967c4b'
TARGET = 'aarch64-unknown-linux-gnu'
STAGES = ('outside', 'accept', 'spawn', 'adopt', 'read', 'reply', 'close', 'readable')
EXTRA = ('wake_one', 'wake_miss', 'wake_all', 'wait_call', 'readable', 'accepted', 'spawn',
         'first_poll', 'tell', 'attend_call', 'steal_attempt', 'stolen', 'reply', 'finished')


def instrument(tree, home, library, listener=False):
    p.archive(p.ROOT, BURST, tree, 'perf/atomic_sites.py', 'perf/atomic_sites.c')
    spec = importlib.util.spec_from_file_location('atomic_sites', tree / 'perf/atomic_sites.py')
    sites = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(sites)
    assert len(sites.OPS) == 17 and len(sites.OPS) + len(EXTRA) <= 32
    sites.probes(library)
    sites.OPS += EXTRA
    if listener:
        sites.OPS = (*sites.OPS[:22], 'probe_join', 'reaped', 'listen_poll', 'tell', 'attend_call',
                     'lock_contended', 'wait_retry', 'reply', 'finished', 'caller_claim')
    futex = library / 'std/src/sys/sync/futex/unix.rs'
    cut(futex, 'unsafe { libc::syscall(SYS_futex, ptr, op, 1) > 0 }', '''let woke = unsafe { libc::syscall(SYS_futex, ptr, op, 1) > 0 };
    crate::sync::atomic::count_site(if woke { 17 } else { 18 });
    woke''')
    cut(futex, 'libc::syscall(SYS_futex, ptr, op, i32::MAX);', '''libc::syscall(SYS_futex, ptr, op, i32::MAX);
        crate::sync::atomic::count_site(19);''')
    cut(futex, 'let r = unsafe {\n            cfg_select! {', '''crate::sync::atomic::count_site(20);
        let r = unsafe {
            cfg_select! {''')
    source = tree / 'perf/atomic_sites.c'
    cut(source, '#include <stdint.h>', '#include "fresh_wakes.c"\n#include <stdint.h>')
    cut(source, '    if (control ||', '    if (op >= 110 && op < 118) { fresh_stage(op - 110); return; }\n    if (control ||')
    cut(source, 'pc * 32 + op', 'pc * 256 + stage * 32 + op')
    cut(source, 'key / 32', 'key / 256')
    cut(source, '"%#lx %lu %lu\\n"', '"%#lx %lu %lu %lu\\n"')
    cut(source, 'atomic_load(&sites[i].count));', 'atomic_load(&sites[i].count), (unsigned long)(key / 32 % 8));')
    cut(source, '    uintptr_t pc =', '    if (op >= 17 && op <= 19) record_wake(op);\n    uintptr_t pc =')
    cut(source, '    FILE *out =', '    dump_wakes();\n    FILE *out =')
    packages = json.loads(subprocess.check_output([*CARGO, 'metadata', '--locked', '--format-version=1'], cwd=home))
    tokio, = [x for x in packages['packages'] if x['name'] == 'tokio']
    assert tokio['version'] == '1.55.0'
    vendor = tree / 'tokio-1.55.0'
    shutil.copytree(Path(tokio['manifest_path']).parent, vendor)
    mark = 'std::sync::atomic::count_site'
    cut(vendor / 'src/util/try_lock.rs', 'Some(LockGuard {', f'{mark}(16); Some(LockGuard {{')
    proto = tree / 'crates/ritsu-core-proto/src'
    claim = 'mark_claim(&mut &self.role, me.worker)'
    cut(proto / 'marks.rs', claim, f'let won = {claim}; if won {{ {mark}(16); }} won')
    for path, condition, dispatch in [
        (vendor / 'src/runtime/io/driver.rs', 'ready.is_readable()',
         'io.set_readiness(Tick::Set, |curr| curr | ready);\n    io.wake(ready);'),
        (proto / 'source.rs', 'event.readable', 'self.report(event.readable, event.writable, signs, wake);'),
        (tree / 'crates/ritsu/src/io/linux.rs', 'true',
         'interest.report_read(\n                    bits.intersects(Flags::RDHUP | Flags::HUP | Flags::ERR | Flags::PRI),\n                );'),
    ]:
        cut(path, dispatch, f'if {condition} {{ {mark}(117); {mark}(21); }} {dispatch} {mark}(110);')
    for path, hook in [
        (vendor / 'src/net/tcp/stream.rs', 'fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<\'_>) -> Poll<io::Result<()>> {'),
        (tree / 'crates/ritsu-http/src/server.rs', 'async fn close(&mut self, linger: Duration) {'),
    ]:
        cut(path, hook, f'{hook} {mark}(116);')
    cut(proto / 'runtime.rs', 'let pile = match self.driver.duty.tell(queued)',
        f'{mark}(25); let pile = match self.driver.duty.tell(queued)')
    cut(proto / 'driver.rs', 'if let Some(call) = self.duty.call(&mut by) {',
        f'if let Some(call) = self.duty.call(&mut by) {{ {mark}(26);')
    if listener:
        cut(library / 'std/src/sys/sync/mutex/futex.rs', 'self.lock_contended();',
            'crate::sync::atomic::count_site(27); self.lock_contended();')
        cut(futex, 'Some(libc::EINTR) => continue,', '''Some(libc::EINTR) => { crate::sync::atomic::count_site(28); continue; }
            Some(libc::EAGAIN) => { crate::sync::atomic::count_site(28); return true; }''')
        cut(source, '    uintptr_t pc =', '    if (op == 16 && syscall(SYS_gettid) == getpid()) op = 31;\n    uintptr_t pc =')
        for name in ('serve', 'moving_serve'):
            path = tree / f'crates/ritsu-http/src/{name}.rs'
            cut(path, 'now(|| tasks.join_next()).await {',
                f'now(|| {{ {mark}(22); tasks.join_next() }}).await {{ {mark}(23);')
        replay = home / 'src/bin/protocells/lifecycle.rs'
        text = replay.read_text()
        assert text.count('rt.block_on(accept)') == 3
        replay.write_text('''async fn polls<F: std::future::Future>(future: F) -> F::Output {
    let mut future = std::pin::pin!(future);
    std::future::poll_fn(|cx| {
        std::sync::atomic::count_site(24);
        std::future::Future::poll(future.as_mut(), cx)
    }).await
}
''' + text.replace('rt.block_on(accept)', 'rt.block_on(polls(accept))'))
    else:
        cut(proto / 'runtime.rs', 'taken.reserve(self.haul.min(HAUL));', f'{mark}(27); taken.reserve(self.haul.min(HAUL));')
        cut(proto / 'runtime.rs', 'locked.queue.take_into(half, taken);',
            f'locked.queue.take_into(half, taken); for _ in 0..half {{ {mark}(28); }}')
    fixture = home / 'src/bin/protocells.rs'
    cut(fixture, 'fn fresh_mark(stage: char, id: u64) {', '''async fn counted<F: std::future::Future>(task: F) -> F::Output {
    unsafe extern "C" { safe fn fresh_stage(next: u32) -> u32; }
    let mut task = std::pin::pin!(task);
    let mut stage = 3;
    std::future::poll_fn(|cx| {
        assert_eq!(fresh_stage(stage), 0);
        let result = std::future::Future::poll(task.as_mut(), cx);
        stage = fresh_stage(0);
        result
    }).await
}
fn fresh_mark(stage: char, id: u64) {
    if stage == 'S' { std::sync::atomic::count_site(112); }
    std::sync::atomic::count_site(match stage { 'A' => 22, 'S' => 23, 'P' => 24, _ => unreachable!() });''')
    cut(fixture, 'let (s, _) = listener.accept()?;', f'{mark}(111); let (s, _) = listener.accept()?;')
    for hook in ('async fn reference(s: impl Socket, cell: Cell, counts: Arc<Counts>) -> Result<()> {',
                 'ritsu_tls::TlsStream<T>: PollRead + PollWrite + Unpin,\n{'):
        cut(fixture, hook, f'{hook} {mark}(114);')
    text = fixture.read_text()
    assert text.count('let result = async {') == 3
    text = text.replace('let result = async {', 'let result = counted(async {')
    text, hits = re.subn(r'}(\s+\.await;\s+finished\(&counts, result\);)', r'})\1', text)
    assert hits == 3
    fixture.write_text(text)
    for needle in ('let id = req.uri().path().trim_start_matches(\'/\').parse()?;',
                   'let bad = ritsu_http::Error::InvalidState("incorrect request body or identity");'):
        cut(fixture, needle, f'{mark}(115); {mark}(29); {needle}')
    done = 'fn finished(counts: &Counts, result: Result<()>) {'
    cut(fixture, done, f'{done}\n    {mark}(30);')
    cut(fixture, '                "stats" => {}', '''                "start" => { std::sync::atomic::count_site(100); line("started"); continue; }
                "stop" => { std::sync::atomic::count_site(101); line("stopped"); continue; }
                "stats" => {}''')
    cut(fixture, 'fn main() -> Result<()> {', '''fn main() -> Result<()> {
    if std::env::args().nth(1).as_deref() == Some("verify") {
        use std::sync::atomic::{self, Ordering::SeqCst};
        let word = AtomicU64::new(0);
        let mutex = std::sync::Mutex::new(());
        atomic::count_site(102);
        word.fetch_add(1, Relaxed);
        assert_eq!(word.load(SeqCst), 1);
        assert_eq!(word.load(Relaxed), 1);
        assert!(word.compare_exchange(0, 1, SeqCst, SeqCst).is_err());
        let guard = mutex.lock().unwrap();
        assert!(mutex.try_lock().is_err());
        drop(guard);
        drop(mutex.try_lock().unwrap());
        atomic::count_site(101);
        return Ok(());
    }''')
    return sites, vendor, source


def frames(binary, pcs):
    if not pcs:
        return {}
    listing = subprocess.check_output(['addr2line', '-aifC', '-e', binary, *pcs], text=True)
    return dict(zip(pcs, re.split('(?m)^0x[0-9a-f]+\n', listing)[1:], strict=True))


def symbolize(sites, binary, raw):
    # Keep the pinned symbolizer's three-column input and preserve its PC order.
    rows = [line.split() for line in raw.read_text().splitlines()]
    raw.rename(raw.with_suffix('.stages'))
    raw.write_text(''.join(f'{pc} {op} {n}\n' for pc, op, n, _ in rows))
    ops = sites.symbolize(binary, raw)
    site_csv(raw, ops, [STAGES[int(row[3])] for row in rows])
    return ops


def site_csv(raw, ops, stages):
    blocks = re.split(r'(?m)^(0x[0-9a-f]+) (\w+) (\d+)\n', raw.with_suffix('.sites').read_text())[1:]
    with raw.with_suffix('.csv').open('w') as f:
        writer = csv.writer(f)
        writer.writerow(['pc', 'operation', 'count', 'phase', 'source', 'symbol'])
        for at, stage in zip(range(0, len(blocks), 4), stages, strict=True):
            pc, op, value, stack = blocks[at:at + 4]
            lines = stack.splitlines()
            pairs = list(zip(lines[::2], lines[1::2], strict=True))
            symbol, source = next(((s, path) for s, path in pairs if re.search(r'/(?:crates|tokio-1.55.0|perf/receive)/', path)), pairs[0])
            writer.writerow([pc, op, value, stage, source, symbol])
    assert sum(map(int, blocks[2::4])) == sum(ops.values())


def wake_csv(binary, raw, ops, names):
    records = [line.split() for line in raw.with_suffix('.wakes').read_text().splitlines()]
    stacks = frames(binary, sorted({pc for _, _, *pcs in records for pc in pcs}))
    with raw.with_suffix('.callers').open('w') as f:
        for pc, stack in stacks.items():
            print(pc, stack, file=f)
    with raw.with_suffix('.reasons.csv').open('w') as f:
        writer = csv.writer(f)
        writer.writerow(['tid', 'thread', 'op', 'callers'])
        for tid, op, *pcs in records:
            writer.writerow([tid, names.get(int(tid), 'unknown'), EXTRA[int(op) - 17], ' '.join(pcs)])
    assert len(records) == sum(ops[k] for k in EXTRA[:3])


def count(tree, home, out, cpus, host, client, listener=False):
    sysroot = subprocess.check_output(['rustc', '+' + b.RUST, '--print', 'sysroot'], text=True).strip()
    library = tree / 'library'
    shutil.copytree(Path(sysroot) / 'lib/rustlib/src/rust/library', library)
    sites, vendor, source = instrument(tree, home, library, listener)
    obj = tree / 'atomic_sites.o'
    arch = ['-march=armv8-a+lse', '-mno-outline-atomics'] if b.ARM else []
    if not b.ARM:
        # The x86 libm feature cache would call the probe from compiler_builtins.
        cut(library / 'compiler-builtins/compiler-builtins/Cargo.toml', 'default = ["arch"]', 'default = []')
        cut(source, '__builtin_return_address(0) - 4', '__builtin_return_address(0) - 1')
        cut(tree / 'perf/fresh_wakes.c', 'w->stack[j] - 4', 'w->stack[j] - 1')
    subprocess.run(['cc', '-O2', '-std=gnu11', *arch, '-c', source, '-o', obj], check=True)
    flags = f'-Crelocation-model=static -Cforce-unwind-tables=yes -Clink-arg={obj}'
    if b.ARM:
        flags += ' -Ctarget-feature=+lse,-outline-atomics'
    env = dict(__CARGO_TESTS_ONLY_SRC_ROOT=str(library), RUSTC_BOOTSTRAP='1', RUSTFLAGS=flags,
               CARGO_PROFILE_RELEASE_DEBUG='2', CARGO_PROFILE_RELEASE_STRIP='none')
    target = TARGET if b.ARM else 'x86_64-unknown-linux-gnu'
    extra = ['--config', f'paths=["{vendor}"]', '--target', target, '-Zbuild-std=std,panic_unwind']
    ordinary = tree / 'ordinary-client'
    shutil.copy2(client, ordinary)
    binaries = build(tree, home, out, extra, env)
    raw = out / 'verify.txt'
    with settings(ATOMIC_SITES=str(raw), FRESH_WAKES=str(raw.with_suffix('.wakes'))):
        subprocess.run([binaries['candidate'], 'verify'], check=True)
    verified = symbolize(sites, binaries['candidate'], raw)
    assert {k: v for k, v in verified.items() if v} == dict(add=1, load=1, compare_exchange=4, swap=2, lock=1, try_lock=1)
    with (out / 'operations.jsonl').open('w', buffering=1) as log:
        for arm, label in order(ARMS, host):
            names = {}
            raw = out / f'{arm}-{label}.txt'

            def observe(stage, proc):
                if stage == 'ready':
                    names.update(task_names(proc.pid))
                    cmd, expected = 'start', 'started'
                else:
                    p.settled(proc, (1016, 1016), 1016)
                    cmd, expected = 'stop', 'stopped'
                print(cmd, file=proc.stdin, flush=True)
                assert proc.stdout.readline().strip() == expected

            # Separate keys keep the client on the ordinary Tokio binary even for the counted Tokio server.
            with settings(ATOMIC_SITES=str(raw), FRESH_WAKES=str(raw.with_suffix('.wakes'))):
                row = p.sample({'tokio': ordinary, 'server': binaries[arm]}, 'server', 'h1', 'fresh', 'paced',
                               cpus, False, 2, observe=observe)
            ops = symbolize(sites, binaries[arm], raw)
            keys = ('reply',) if listener else ('accepted', 'spawn', 'first_poll', 'reply', 'finished')
            assert all(ops[k] == row['requests'] for k in keys)
            wake_csv(binaries[arm], raw, ops, names)
            print(json.dumps(dict(arm=arm, label=label, operations=ops, **row)), file=log)


# Linux asm-generic numbers on aarch64. Do not record pointers or buffers.
CALLS = {21: 'epoll_ctl', 22: 'epoll_pwait', 57: 'close', 64: 'write', 66: 'writev', 98: 'futex',
         206: 'sendto', 207: 'recvfrom', 210: 'shutdown', 211: 'sendmsg', 212: 'recvmsg',
         242: 'accept4', 441: 'epoll_pwait2'}


class Timeline(Trace):
    def __call__(self, stage, proc):
        if stage == 'ready':
            self.pid = proc.pid
            self.threads('before', proc.pid)
            source = self.path / 'kernel.bt'
            source.write_text(f'''
BEGIN {{ printf("start\\n"); }}
tracepoint:raw_syscalls:sys_enter /pid == {proc.pid}/ {{
    $op = (args.id == 98 || args.id == 21) ? args.args[1] : 0;
    printf("C %llu %d %ld %lu\\n", nsecs(monotonic), tid, args.id, $op);
}}
tracepoint:raw_syscalls:sys_exit /pid == {proc.pid}/ {{
    printf("X %llu %d %ld %ld\\n", nsecs(monotonic), tid, args.id, args.ret);
}}
tracepoint:sched:sched_switch /pid == {proc.pid} && args.prev_state != 0/ {{
    printf("B %llu %d 0 0\\n", nsecs(monotonic), tid);
}}
tracepoint:sched:sched_waking /pid == {proc.pid}/ {{
    printf("W %llu %d %d 0\\n", nsecs(monotonic), tid, args.pid);
}}
interval:s:5 {{ exit(); }}
END {{ printf("end\\n"); }}
''')
            self.launch(source)
        else:
            p.settled(proc, (1016, 1016), 1016)
            self.threads('after', proc.pid)


def summarize(lines, pid):
    if lines.count('start') != 1 or lines.count('end') != 1:
        raise ValueError('incomplete timeline')
    counts, idle, wakes = Counter(), defaultdict(list), defaultdict(list)
    events = []
    for line in lines:
        if line.strip() and line not in ('start', 'end'):
            kind, tick, tid, number, arg = line.split()
            events.append((int(tick), int(tid), kind, int(number), int(arg)))
    pending = {}
    for tick, tid, kind, number, arg in sorted(events):
        if kind == 'B':
            idle[tid].append(tick)
        elif kind == 'W':
            if pending.get(tid) == 'wake':
                counts['kernel_targets'] += 1
        elif kind == 'C':
            name = CALLS.get(number, 'other')
            if name == 'futex':
                name = {0: 'wait', 1: 'wake', 9: 'wait'}.get(arg & 127, 'other_futex')
            if name == 'epoll_ctl':
                name += {1: '_add', 2: '_del', 3: '_mod'}[arg]
            pending[tid] = name
        elif kind == 'X':
            name = pending.pop(tid, None)
            if name is None:
                # The acceptor was already waiting when the trace attached.
                if number == 242 and arg >= 0:
                    counts['accept4'] += 1
                continue
            if name == 'accept4' and arg < 0:
                counts['accept_error'] += 1
                continue
            counts[name] += 1
            if name == 'wake':
                counts['woken'] += max(0, arg)
                if arg > 0:
                    wakes[tid].append(tick)
            elif name in ('recvfrom', 'recvmsg', 'sendto', 'sendmsg', 'writev'):
                counts[f'{name}_bytes'] += max(0, arg)
        else:
            raise ValueError(kind)
    for who in ('acceptor', 'other'):
        gaps = []
        for tid, ticks in wakes.items():
            if (tid == pid) != (who == 'acceptor'):
                continue
            for tick in ticks:
                at = bisect.bisect_right(idle[tid], tick)
                if at < len(idle[tid]):
                    gaps.append(idle[tid][at] - tick)
        counts[f'{who}_next_block_n'] = len(gaps)
        counts[f'{who}_next_block_median_ns'] = statistics.median(gaps) if gaps else None
    return dict(counts)


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('--out', type=Path, required=True)
    cli.add_argument('--host', type=int, required=True)
    args = cli.parse_args()
    cpus = p.placement(False)
    if not (b.ARM and b.LINUX and cpus[2] == 2 and cpus[3] and 'atomics' in Path('/proc/cpuinfo').read_text().split()
            and os.getenv('GITHUB_ACTIONS') == 'true'):
        cli.error('need a hosted ARM64 LSE runner and separate server, client and trace CPUs')
    out = args.out.resolve()
    out.mkdir(exist_ok=True)
    (out / 'placement.json').write_text(json.dumps(cpus) + '\n')
    with tempfile.TemporaryDirectory() as tmp:
        tree = Path(tmp)
        p.archive(p.ROOT, 'HEAD', tree)
        home = prepare(tree)
        binaries = build(tree, home, out)
        with (out / 'timeline.jsonl').open('w', buffering=1) as log:
            windows = [(case, arm, label) for case in ('external', 'serve', 'spawned')
                       for arm, label in order(ARMS, args.host)]
            for case, arm, label in windows:
                trace = Timeline(out / f'trace-{case}-{arm}-{label}', tuple(map(int, cpus[0].split(','))),
                                 [int(cpus[1])], int(cpus[3]))
                env = {'RITSU_FRESH_MARKS': str(trace.path / 'marks.tsv')} if case == 'external' else {'FRESH_LISTENER': case}
                try:
                    with settings(**env):
                        row = p.sample(binaries, arm, 'h1', 'fresh', 'paced', cpus, False, 2, observe=trace)
                    trace.finish()
                except Failure as error:
                    print(json.dumps(dict(case=case, arm=arm, label=label, tool_failure=str(error))), file=log)
                    break
                calls = summarize((trace.path / 'kernel.txt').read_text().splitlines(), trace.pid)
                print(json.dumps(dict(case=case, arm=arm, label=label, calls=calls, **row)), file=log)
        count(tree, home, out, cpus, args.host, binaries['tokio'])


if __name__ == '__main__':
    main()
