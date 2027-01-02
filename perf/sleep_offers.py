"""One five-host comparison of two notification rules. Build only disposable variants."""
import subprocess as sp

import sleep_parts as p
import sleep_wakes

CANDIDATE = '39c8cbef2429711bb0d1741866bdafaa7b23e7ef651dface215b51537fe67fae'
ARMS = ('base', 'trial', 'batch', 'unlock', 'joint')


def variants():
    arms = p.sources(CANDIDATE)
    trial = arms.pop('previous')
    if trial != arms['trial']:
        raise ValueError('recheck the candidate control')
    # Fold only local calls. All runnable pushes still go through the same lock.
    runtime = p.once(trial['runtime.rs'], '        self.offer(pile);\n    }\n\n    /// Give a task from outside',
                     '''        if !batch { self.offer(pile); }
    }

    /// Give a task from outside''')
    runtime = p.once(runtime, '        locked.push_woken(task).by_itself();', '''        let batch = current.as_ref().is_some_and(|c| c.turn.batch.get());
        locked.push_woken(task).by_itself();''')
    driver = p.once(trial['driver.rs'], '        self.collect(scratch, false);', '''        let timers = !scratch.returned_events && scratch.events.is_empty();
        self.collect(scratch, false);''')
    driver = p.once(driver, 'delivering(&scratch.wakers)', 'delivering(&scratch.wakers, timers)')
    turn = trial['runtime/self_wait.rs']
    turn = p.once(turn, '    deferred: Cell<bool>,', '    deferred: Cell<bool>,\n    pub(super) batch: Cell<bool>,')
    turn = p.once(turn, 'delivering(batch: &[Waker])', 'delivering(batch: &[Waker], timers: bool)')
    turn = p.once(turn, 'struct Delivery(Option<(Rc<Current>, Option<*const ()>)>);',
                  'struct Delivery(Option<(Rc<Current>, Option<*const ()>, bool)>);')
    turn = p.once(turn, 'if let Some((c, old)) = &self.0 {', '''if let Some((c, old, prior)) = &self.0 {
                if c.turn.batch.replace(*prior) {
                    let shared = &c.home.shared;
                    let me = c.home.worker;
                    let left = shared.workers[me].lock().queue.movable();
                    shared.offer(Pile::behind(me, left));
                }''')
    turn = p.once(turn, '        (c, old)', '''        let fold = timers && (2..=32).contains(&batch.len())
            && c.turn.polling.get().is_none() && batch.iter().all(|w| c.turn.known(w));
        let prior = c.turn.batch.replace(fold);
        (c, old, prior)''')
    batch = {'runtime.rs': runtime, 'driver.rs': driver, 'runtime/self_wait.rs': turn}

    # Keep the promise and decision under the gate; do not recheck after unlocking.
    look = trial['runtime/lookout.rs']
    look = p.once(look, '                attend();\n                self.bell.notify_one();',
                  '                attend();\n                drop(gate);\n                self.bell.notify_one();')
    assert look.count('self.cover_alarm(&mut gate, due);') == 2
    look = look.replace('self.cover_alarm(&mut gate, due);', 'self.cover_alarm(gate, due);')
    look = p.once(look, 'fn cover_alarm(&self, gate: &mut Gate,', "fn cover_alarm(&self, mut gate: MutexGuard<'_, Gate>,")
    look = p.once(look, '''        if gate.alarm.cover(due) || was_resting {
            self.bell.notify_one();
        }
        gate.clock.quiet = false;''', '''        let notify = gate.alarm.cover(due) || was_resting;
        gate.clock.quiet = false;
        drop(gate);
        if notify { self.bell.notify_one(); }''')
    unlock = {'runtime/lookout.rs': look}
    arms['batch'] = {**trial, **batch}
    arms['unlock'] = {**trial, **unlock}
    arms['joint'] = {**trial, **batch, **unlock}
    return arms


def count(out, scratch, cpus):
    root = scratch / 'copy'
    root.mkdir()
    archive = sp.check_output(['git', 'archive', CANDIDATE, 'Cargo.toml', 'Cargo.lock', 'crates', 'perf/h2-server'])
    sp.run(['tar', '-x', '-C', root], input=archive, check=True)
    sleep_wakes.prepare(root)
    sp.run(['cargo', '+' + p.b.RUST, 'build', '--release', '--locked', '-p', 'ritsu-core-proto',
            '--features', 'replacement-candidate', '--bin', 'wakes'], cwd=root, check=True)
    directory = out / 'wakes'
    directory.mkdir()
    result = sp.check_output(['taskset', '-c', ','.join(map(str, cpus[0])), 'strace', '-f', '-qq', '-e',
                              'trace=futex,write', '-o', 'trace', root / 'target/release/wakes'], cwd=directory,
                             text=True, timeout=60)
    (directory / 'result').write_text(result)
    start, end, progress = result.splitlines()
    assert start == 'WINDOW_BEGIN' and end == 'WINDOW_END' and int(progress.split()[1]) > 0
    sleep_wakes.report(directory)


def rows(out, scratch, cpus, pin, cmd, order, run):
    for n in range(2):
        for arm in order(ARMS, n):
            command = pin + cmd(arm)
            run('sleep-100', 'sleep', arm, n, lambda: p.sleep(command, 100))
            run('sleep-100', 'steady', arm, n, lambda: p.steady(command, 'sleep-100', scratch / 'window.log'))
            run('sleep-1', 'calls', arm, n, lambda: p.residual(cmd(arm), 'sleep', cpus[0]))


def pilot(args, scratch, cpus):
    failed = False
    try:
        count(args.out, scratch, cpus)
    except (AssertionError, IndexError, KeyError, ValueError, sp.SubprocessError) as error:
        # Keep independent native samples even if this host cannot reconcile its trace.
        (args.out / 'invalid-count.txt').write_text(repr(error))
        failed = True
    p.build(scratch, variants(), probe_only=True)
    status = p.report(args.host, args.out, scratch, cpus, echo_arms=(), follow_up=rows, held_arms=ARMS[1:])
    return status or int(failed)


if __name__ == '__main__':
    raise SystemExit(p.main(pilot))
