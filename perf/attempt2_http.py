"""Rehearse only the alarm path on a pinned public moving-core checkout for HTTP counts."""
from pathlib import Path
import shutil
import subprocess

import baseline as b

PUBLIC = '43cf6c08d1c58c18e8904a1ce107465a3a93877be453ce019367104b4cc0241b'


def port(public, prototype):
    """Copy the shared alarm path, leaving the public adapters and HTTP fixture unchanged."""
    def moved(text):
        return (text.replace('ritsu_model', 'ritsu_core_model')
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
    text = replace(text, first, moved(span(latest, '        self.collect_timers(scratch);\n    }', first)) + first)
    text = replace(text, '        // Only the first timer of a store can be the first thing that needs a waiter.\n',
                   moved(span(latest, '        if first\n            && current.is_some()', '        if by.is_some() {')))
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
    file.write_text(text)


def build_pair(scratch):
    tree = scratch / 'public'
    tree.mkdir()
    tar = subprocess.check_output(['git', 'archive', PUBLIC])
    subprocess.run(['tar', '-xf', '-', '-C', tree], input=tar, check=True)
    args = ['cargo', f'+{b.RUST}', 'build', '--locked', '--release', '--bin', 'probe']
    cwd = tree / 'perf/baseline'
    exe = cwd / 'target/release/probe'
    subprocess.run(args, cwd=cwd, check=True)
    shutil.copy2(exe, scratch / 'http-before')
    port(tree / 'crates/ritsu/src/core', b.ROOT.parent / 'crates/ritsu-core-proto/src')
    subprocess.run(args, cwd=cwd, check=True)
    shutil.copy2(exe, scratch / 'http-after')
