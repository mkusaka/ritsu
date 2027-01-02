"""Rehearse only the alarm path on a pinned public moving-core checkout for HTTP counts."""
from pathlib import Path
import shutil
import subprocess

import baseline as b

PUBLIC = '43cf6c08d1c58c18e8904a1ce107465a3a93877be453ce019367104b4cc0241b'


def port(public, prototype):
    """Copy the shared alarm path, leaving the public adapters and HTTP fixture unchanged."""
    trial = (prototype / 'runtime/self_wait.rs').exists()

    def moved(text):
        return (text.replace('#[cfg(feature = "replacement-candidate")]', '')
                .replace('ritsu_model', 'ritsu_core_model')
                .replace('crate::runtime', 'crate::moving_core::runtime')
                .replace('crate::metrics', 'crate::moving_core::metrics'))

    def span(text, start, stop):
        begin = text.index(start)
        return text[begin:text.index(stop, begin + len(start))]

    def replace(text, old, new):
        if text.count(old) != 1:
            raise ValueError(f'public alarm anchor was not unique: {old[:90]}')
        return text.replace(old, new, 1)

    (public / 'runtime/alarm_look.rs').write_text((prototype / 'runtime/alarm_look.rs').read_text())
    file = public / 'runtime.rs'
    text = file.read_text()
    text = replace(text, 'mod arming;', 'mod alarm_look;\nmod arming;')
    text = replace(text, 'mod lookout;', 'mod lookout;\npub(crate) use lookout::Lookout;')
    text = replace(text, 'lookout: lookout::Lookout,', 'lookout: Arc<Lookout>,')
    text = replace(text, 'let driver = Arc::new(Driver::new(self.workers, duty)?);', '''let lookout = Arc::new(Lookout::new());
        let driver = Driver::new(self.workers, duty)?;
        let driver = Arc::new(if lookout_watches(self.watch) {
            driver.with_alarm_lookout(lookout.clone())
        } else {
            driver
        });''')
    if trial:
        shutil.copy2(prototype / 'runtime/self_wait.rs', public / 'runtime/self_wait.rs')
        latest = (prototype / 'runtime.rs').read_text()
        for anchor, stop in [('mod queue;\n', '#[cfg(all(test,'),
                             ('    woken: Cell<Option<usize>>,\n', '    home: Arc<Home>'),
                             ('        woken: Cell::new(None),\n', '        home,'),
                             ('            queued.by_itself();\n', '            shared.offer(pile);'),
                             ('                again = run(current, task);\n            }\n', '            #[cfg(feature = "metric-times")]')]:
            text = replace(text, anchor, moved(span(latest, anchor, stop)).replace('Asleep::<SWEEP>', 'Asleep'))
        text = replace(text, 'Pile::behind(home.worker, movable)', 'Pile::behind(current().unwrap().home.worker, movable)')
        text = replace(text, 'const READ_CLOCK: u32 = 32;', 'const READ_CLOCK: u32 = 1;')
        start = '        locked.push_woken(task).by_itself();'
        stop = '        drop(locked);'
        text = replace(text, span(text, start, stop), moved(span(latest, '        let offer = self.driver.has_alarm_lookout()', stop)))
        text = replace(text, '        let mut need = self.driver.duty.offer(pile);',
                       '        let mut need = self.driver.duty.offer(pile);\n        if offer { self.call(need.take()); }')
        anchor = '        let driver = &self.shared.driver;\n'
        text = replace(text, anchor, anchor + '        self.current.turn.transfer(driver, in_queue);\n')
        task = public / 'task.rs'
        ref = '    /// A reference that can cancel the task'
        method = span((prototype / 'task.rs').read_text(), '    pub(crate) fn wake_data', ref)
        body = replace(task.read_text(), ref, method + ref)
        timers = public / 'timers.rs'
        timers.write_text(moved((prototype / 'timers.rs').read_text()).replace('crate::sys', 'crate::moving_core::sys')
                          .replace('crate::task', 'crate::moving_core::task'))
        shutil.copy2(prototype / 'timers/queue.rs', public / 'timers/queue.rs')
        anchor = '        let polled = catch_unwind(AssertUnwindSafe(|| running.poll_future(&mut context)));'
        task.write_text(replace(body, anchor,
                                '        let poll = crate::moving_core::runtime::begin_poll::<H>(&waker);\n' + anchor + '\n        drop(poll);'))
    file.write_text(replace(text, 'lookout: lookout::Lookout::new(),', 'lookout,'))

    file = public / 'driver.rs'
    text = file.read_text()
    latest = (prototype / 'driver.rs').read_text()
    text = replace(text, '    timers: Timers<Use>,', '    timers: Timers<Use>,\n    alarm_lookout: Option<Arc<crate::moving_core::runtime::Lookout>>,')
    text = replace(text, '            timers: Timers::new(workers),', '            timers: Timers::new(workers),\n            alarm_lookout: None,')
    method = span(latest, '    pub(crate) fn with_alarm_lookout', '    pub(crate) fn owned')
    method = method[:method.rindex('    #[cfg(')] if '    #[cfg(' in method else method
    text = replace(text, '    pub(crate) fn new(workers:', moved(method) + '    pub(crate) fn new(workers:')
    first = '        let end = |one| self.duty.remove(one);'
    if 'self.collect_timers(scratch, gated)' in latest:
        text = replace(text, 'self.collect(scratch);\n        crate::moving_core::task::deliver',
                       'self.collect(scratch, false);\n        crate::moving_core::task::deliver')
        text = text.replace('self.collect(scratch);', 'self.collect(scratch, true);')
        text = replace(text, 'fn collect(&self, scratch: &mut Scratch)', 'fn collect(&self, scratch: &mut Scratch, gated: bool)')
        text = replace(text, first, moved(span(latest, '        self.collect_timers(scratch, gated);', first)) + first)
        take = '        self.timers.take_due(&mut scratch.wakers, end);'
        text = replace(text, take, span(latest, '        if gated {', '        #[cfg(feature = "counters")]').rstrip())
    else:
        text = replace(text, first, moved(span(latest, '        self.collect_timers(scratch);\n    }', first)) + first)
    event_cover = '    fn begin_event_wait(&self)' in latest
    alarm = latest[latest.index('    pub(crate) fn alarm('):]
    enroll = '        if let Some(lookout) = &self.alarm_lookout' if event_cover else '        if first\n            && current.is_some()'
    text = replace(text, '        // Only the first timer of a store can be the first thing that needs a waiter.\n',
                   moved(span(alarm, enroll, '        if by.is_some() {')))
    if event_cover:
        text = replace(text, '    events: Vec<Event>,', '    events: Vec<Event>,\n    returned_events: bool,')
        text = replace(text, '            events: Vec::new(),', '            events: Vec::new(),\n            returned_events: false,')
        signature = next(line for line in text.splitlines() if 'fn collect(&self, scratch:' in line)
        text = replace(text, signature, signature + '\n        scratch.returned_events = false;')
        event = '        } else if !scratch.events.is_empty() {'
        text = replace(text, event, event.replace('!scratch.events', 'scratch.returned_events || !scratch.events'))
        signal = '        !scratch.events.is_empty()\n            || self'
        text = replace(text, signal, '        scratch.returned_events\n            || !scratch.events.is_empty()\n            || !scratch.wakers.is_empty()\n            || self')
        wait = '            self.queue.wait(raw, events, false, first, limit);'
        native = moved(span(latest, '    fn begin_event_wait(&self)', '    pub(crate) fn split_wait'))
        native = native[:native.rindex('    #[cfg(')]
        text = replace(text, '    /// Wait in the queue, or for the bell', native + '    /// Wait in the queue, or for the bell')
        body = wait
        if trial:
            anchor = '        crate::moving_core::task::deliver(&mut scratch.wakers);'
            text = replace(text, anchor, '        let _delivery = crate::moving_core::runtime::delivering(&scratch.wakers);\n' + anchor)
            anchor = '    pub(crate) fn alarm('
            text = replace(text, anchor, moved(span(latest, '    pub(crate) fn has_alarm_lookout', anchor)) + anchor)
            text = replace(text, '        let mut by = None;',
                           moved(span(alarm, '        let deferred =', '        let (alarm, first) =')))
            anchor = '        self.timers.renew(alarm, waker)'
            text = replace(text, anchor, '        self.cover_first();\n' + anchor)
        text = replace(text, wait, '            self.begin_event_wait();\n' + body)
        fetched = '            crate::moving_core::metrics::fetched(events.len(), scratch.capacity);'
        text = replace(text, fetched, fetched + '\n            self.end_event_wait(scratch);')
    file.write_text(text)

    file = public / 'runtime/lookout.rs'
    text = file.read_text()
    latest = (prototype / 'runtime/lookout.rs').read_text()
    text = replace(text, 'use super::{\n', 'use super::{\n    alarm_look::{AlarmLook, Enroll},\n')
    signature = "    state: &'a Mutex<State>,\n    gate: MutexGuard<'a, State>,\n    deadline: Instant,\n) -> MutexGuard<'a, State> {"
    text = replace(text, signature, signature.replace('State', 'Gate'))
    wrapper = span(latest, 'struct Gate {', '    // Mutated and sampled only with the state lock held.')
    text = replace(text, 'pub(super) struct Lookout {\n    state: Mutex<State>,\n    bell: Condvar,\n', wrapper)
    text = replace(text, 'state: Mutex::new(State::new()),', 'state: Mutex::new(Gate { clock: State::new(), alarm: AlarmLook::new() }),')
    text = replace(text, 'self.state.lock().unwrap().enter();', 'self.state.lock().unwrap().clock.enter();')
    text = replace(text, 'if state.leave() {', 'if state.clock.leave() {')
    text = replace(text, span(text, '    pub(super) fn stop', '\nimpl Shared'), moved(span(latest, '    pub(crate) fn enroll_alarm', '\nimpl Shared')))
    text = replace(text, '&self.lookout;', '&*self.lookout;')
    text = replace(text, span(text, '            while !gate.stopped', '            #[cfg(feature = "counters")]\n            if action'),
                   moved(span(latest, '            let regular = later(start, interval);', '            #[cfg(feature = "counters")]\n            if action')))
    text = replace(text, 'while gate.resting', 'while gate.clock.resting').replace('gate.sleepers', 'gate.clock.sleepers')
    if event_cover:
        text = replace(text, '                    self.driver.attend(None);\n                    gate = state.lock().unwrap();',
                       '                    gate = state.lock().unwrap();\n                    if !gate.alarm.event_waiting() {\n                        self.driver.attend(None);\n                    }')
    file.write_text(text)


def build_pair(scratch, *, deadline_aware=None):
    tree = scratch / 'public'
    tree.mkdir()
    tar = subprocess.check_output(['git', 'archive', PUBLIC])
    subprocess.run(['tar', '-xf', '-', '-C', tree], input=tar, check=True)
    args = ['cargo', f'+{b.RUST}', 'build', '--locked', '--release', '--bin', 'probe']
    cwd = tree / 'perf/baseline'
    exe = cwd / 'target/release/probe'
    subprocess.run(args, cwd=cwd, check=True)
    public = tree / 'crates/ritsu/src/core'
    shutil.copy2(exe, scratch / ('http-ring' if deadline_aware else 'http-before'))
    if deadline_aware:
        paths = [Path(name) for name in ('driver.rs', 'runtime/lookout.rs', 'runtime.rs')]
        saved = [(public / path).read_bytes() for path in paths]
        prior = scratch / 'deadline-aware'
        (prior / 'runtime').mkdir(parents=True)
        for path in (*paths, Path('runtime/alarm_look.rs')):
            data = subprocess.check_output(['git', 'show', f'{deadline_aware}:crates/ritsu-core-proto/src/{path}'])
            (prior / path).write_bytes(data)
        port(public, prior)
        subprocess.run(args, cwd=cwd, check=True)
        shutil.copy2(exe, scratch / 'http-before')
        for path, data in zip(paths, saved, strict=True):
            (public / path).write_bytes(data)
    prototype = b.ROOT.parent / 'crates/ritsu-core-proto/src'
    port(public, prototype)
    subprocess.run(args, cwd=cwd, check=True)
    shutil.copy2(exe, scratch / 'http-after')
