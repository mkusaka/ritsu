"""Shared timerfd: isolate wake offers before testing grouping and affinity. Free pilots only."""
import json
import os
from pathlib import Path
import re
import subprocess as sp
import time

import baseline as b
from replacement_judge import depth_ok
import sleep_parts as p

PREVIOUS = '0fe551e5dd0077d80ad7f9f971e8dc4ebb04566434d984764e07680985342baf'
BURST = ('base', 'previous', 'trial', 'poll', 'quiet')
CONTROL = ('ritsu', 'tokio', 'base', 'trial')


def variants(store):
    arms = p.sources(PREVIOUS)
    if store:
        del arms['previous']
        return arms
    # Negative controls only. Neither can offer a forwarded wake before its callback blocks.
    trial = arms['trial']
    for name, predicate in [('poll', 'self.polling.get().is_none()'), ('quiet', 'true')]:
        file = 'runtime/self_wait.rs'
        old = 'self.direct.get() == Some(task.wake_data()) && self.polling.get().is_none()'
        arms[name] = {**trial, file: p.once(trial[file], old, f'({old}) || {predicate}')}

    # Test a short trailing window only on this waiter's next block after a real expiry.
    driver = p.once(trial['driver.rs'], '    returned_events: bool,', '    returned_events: bool,\n    until: Option<Instant>,')
    driver = p.once(driver, '            returned_events: false,', '            returned_events: false,\n            until: None,')
    driver = p.once(driver, '                    self.collect(scratch, true);', '''                    let before = scratch.wakers.len();
                    self.collect(scratch, true);
                    if !had_events && scratch.wakers.len() > before {
                        scratch.until = sys::time::now().checked_add(std::time::Duration::from_micros(20));
                    }''')
    driver = p.once(driver, '            let first = || self.timers.first();', '''            let until = scratch.until.take();
            let first = || self.timers.first().map(|due| {
                if let Some(end) = until {
                    if due < end && sys::time::now() < due { return end; }
                }
                due
            });''')
    arms['group'] = {**trial, 'driver.rs': driver}
    assert set(arms) == set(BURST) | {'group'}
    return arms


# The per-thread snapshot from exp/stage2-attribution ab0f082f, sleep_attribution.py.
def snapshot(pid):
    rows = {}
    for task in Path(f'/proc/{pid}/task').iterdir():
        line = (task/'stat').read_text()
        tail = line.rsplit(')', 1)[1].split()
        stats = [int(x) for x in (task/'schedstat').read_text().split()]
        switches = [int(l.split()[1]) for l in (task/'status').read_text().splitlines() if l.split(':')[0] in
                    ('voluntary_ctxt_switches', 'nonvoluntary_ctxt_switches')]
        rows[task.name] = [line.split('(', 1)[1].rsplit(')', 1)[0], int(tail[11]), int(tail[12]), stats[0], *switches]
    return rows


def threads(command):
    with sp.Popen([*command, 'sleep-100', '0'], stdout=sp.PIPE, text=True) as child:
        if child.stdout.readline().strip() != 'WINDOW_BEGIN':
            raise ValueError('missing start')
        before = snapshot(child.pid)
        time.sleep(1.8)
        after = snapshot(child.pid)
        end, counts = child.communicate(timeout=30)[0].splitlines()
        n, least = map(int, counts.split())
        if child.returncode or end != 'WINDOW_END' or least < 1 or before.keys() != after.keys():
            raise ValueError('invalid thread window')
        return dict(n=n, least=least, threads={tid: [stats[0], *[v - w for v, w in zip(stats[1:], before[tid][1:], strict=True)]]
                                               for tid, stats in after.items()})


def gate_rows(out, scratch, cpus, pin, cmd, order, run):
    for cell in b.DEPTH_ONE:
        for n in range(2):
            for arm in order(CONTROL, n):
                def depth():
                    row = b.depth_sample(cell, f'{arm}@w1', cpus, server_command=cmd(arm, 'server'))
                    if not depth_ok({**row, 'isolated': True}):
                        raise ValueError(f'invalid depth: {row}')
                    return dict(cpu=row['cpu_us'], p99=row['p99_us'], rate=row['per_second'])
                run(cell, 'depth', arm, n, depth)
    for n in range(3):
        for arm in order(('base', 'trial'), n):
            exe = 'http-before' if arm == 'base' else 'http-after'
            run('http', 'calls', arm, n, lambda: p.residual([scratch / exe, 'ritsu'], 'http', cpus[0]))
        for arm in order((*CONTROL, 'group'), n):
            run('sleep-1', 'sleep', arm, n, lambda: p.sleep(pin + cmd(arm), 1))
            run('sleep-1', 'calls', arm, n, lambda: p.residual(cmd(arm), 'sleep', cpus[0]))
        for arm in order((*CONTROL, 'group', 'local', 'both'), n):
            command = pin + cmd(arm)
            run('sleep-100', 'sleep', arm, n, lambda: p.sleep(command, 100))
            run('sleep-100', 'steady', arm, n, lambda: p.steady(command, 'sleep-100', scratch / 'window.log'))
            run('sleep-100', 'threads', arm, n, lambda: threads(command))


def stacks(command, scratch, path):
    # As in sleep_attribution, use software samples with DWARF, never sampled timing.
    raw = scratch / 'record.data'
    text = sp.check_output(['perf', 'record', '-q', '-F', '1999', '-e', 'cpu-clock:u', '--call-graph', 'dwarf,8192',
                            '-o', raw, '--', *command, 'sleep-10000', '200'], text=True, timeout=120)
    if int(text.split()[0]) != 2_000_000:
        raise ValueError('incomplete stack run')
    with path.open('w') as stream:
        sp.run(['perf', 'script', '-i', raw, '-F', 'comm,tid,event,ip,sym,dso'], stdout=stream, check=True, timeout=120)
    if not path.stat().st_size:
        raise ValueError('empty stack run')
    return dict(n=2_000_000)


def sites(binary, path):
    # Extend tokio_gap.py at a74f9ceb: retain each call instruction and its inlined caller.
    asm = sp.check_output(['objdump', '-d', binary], text=True)
    calls = re.findall(r'^\s*([0-9a-f]+):.*\bbl?\s+[0-9a-f]+ <(__aarch64_[^>]+)>', asm, re.M)
    if not calls:
        raise ValueError('no outlined sites')
    output = sp.check_output(['addr2line', '-aifC', '-e', binary], text=True,
                             input=''.join(addr + '\n' for addr, _ in calls))
    frames = re.split(r'^0x[0-9a-f]+\n', output, flags=re.M)[1:]
    path.write_text(json.dumps(list(zip(calls, frames, strict=True))))
    return dict(n=len(calls))


def store_rows(out, scratch, cpus, pin, cmd, order, run):
    for n in range(3):
        for arm in order(CONTROL, n):
            command = pin + cmd(arm)
            run('sleep-10000', 'sleep', arm, n, lambda: p.sleep(command, 10000))
            run('sleep-10000', 'steady', arm, n, lambda: p.steady(command, 'sleep-10000', scratch / 'window.log'))
        for arm in order(('base', 'trial'), n):
            command = pin + cmd(arm, 'profile')
            if n == 0 and os.uname().machine == 'aarch64':
                run('sleep-10000', 'sites', arm, n, lambda: sites(command[-2], out / f'{arm}-sites.json'))
            run('sleep-10000', 'stacks', arm, n, lambda: stacks(command, scratch, out / f'{arm}-{n}.stacks'))


def pilot(args, scratch, cpus):
    p.build(scratch, variants(args.store), store=args.store)
    return p.report(args.host, args.out, scratch, cpus, echo_arms=BURST,
                    follow_up=store_rows if args.store else gate_rows, store=args.store)


if __name__ == '__main__':
    raise SystemExit(p.main(pilot))
