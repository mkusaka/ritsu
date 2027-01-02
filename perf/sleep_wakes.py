"""Count notification sites and outcomes in a disposable Linux copy, never in timed builds."""
from bisect import bisect_right
from collections import Counter, defaultdict, deque
from pathlib import Path
import re
import sys

from sleep_parts import SRC, between, once


# Record the ordering of calls, not elapsed time. No logging lock or per-event syscall.
LOG = '''
use std::{cell::{Cell, RefCell}, io::Write, sync::atomic::{AtomicUsize, Ordering}};
static NEXT: AtomicUsize = AtomicUsize::new(0);
#[derive(Default)]
struct Events(Vec<(usize, &'static str, usize)>);
impl Drop for Events {
    fn drop(&mut self) {
        let tid = std::fs::read_link("/proc/thread-self").unwrap();
        let mut out = std::io::BufWriter::new(std::fs::File::create(
            format!("{}.events", tid.file_name().unwrap().to_str().unwrap())).unwrap());
        for (seq, key, value) in &self.0 { writeln!(out, "{seq} {key} {value}").unwrap(); }
    }
}
thread_local! {
    static TRACE: RefCell<Events> = RefCell::default();
    pub static SITE: Cell<&'static str> = const { Cell::new("unknown") };
}
pub fn note(key: &'static str, value: usize) {
    TRACE.with_borrow_mut(|log| log.0.push((NEXT.fetch_add(1, Ordering::Relaxed), key, value)));
}
pub fn address<T>(key: &'static str, item: &T) { note(key, std::ptr::from_ref(item) as usize); }
'''


def prepare(dest):
    # Never rewrite the checkout, even temporarily.
    src = dest / SRC
    assert not src.samefile(SRC)
    (src / 'wake_trace.rs').write_text(LOG)
    with (src / 'lib.rs').open('a') as lib:
        lib.write('\nmod wake_trace;\n')

    def patch(name, edits):
        file = src / name
        text = file.read_text()
        for anchor, replacement in edits:
            text = once(text, anchor, replacement)
        file.write_text(text + ('\nuse crate::wake_trace as wt;\n' if 'wt::' in text else ''))

    def before(anchor, code):
        return anchor, code + '\n' + anchor

    def site(anchor, label):
        return before(anchor, f'wt::SITE.set("{label}");')

    patch('timers.rs', [before('    pub(crate) fn new(workers: usize) -> Self {', '''
    pub(crate) fn addresses(&self) {
        for store in &self.stores { wt::address("store", &store.waiting); }
    }''')])
    patch('sys/epoll.rs', [before('impl Queue {', '''
impl Queue {
    pub(crate) fn addresses(&self) { wt::address("timerfd", &self.alarm); }
}''')])
    patch('driver.rs', [
        before('    pub(crate) fn moved(&self)', '''
    pub(crate) fn addresses(&self) {
        self.timers.addresses();
        self.queue.addresses();
        for bell in &self.bells {
            wt::address("private", &bell.0.rung);
            wt::address("interlock", &bell.0.lock);
        }
    }'''),
        before('        self.rung.notify_one();', 'wt::address(wt::SITE.replace("unknown"), &self.rung);'),
        ('None => guard = self.rung.wait(guard).unwrap(),',
         'None => { guard = self.rung.wait(guard).unwrap(); wt::address("return", &self.rung); },'),
        before('                    drop(self.rung.wait_timeout(guard, limit).unwrap());', 'wt::note("limited", 0);'),
        before('        let end = |one| self.duty.remove(one);', 'let was = scratch.wakers.len();'),
        before('        #[cfg(feature = "counters")]\n        if !scratch.wakers.is_empty()',
               'if scratch.wakers.len() > was { wt::note("due", scratch.wakers.len() - was); }'),
        site('            if let Some(call) = self.duty.call(&mut by)', 'attendance'),
        site('                self.unpark(waiter);', 'rearm'),
    ])
    patch('runtime.rs', [
        before('        let homes: Vec<_> = (0..self.workers)', '''
        shared.driver.addresses();
        for worker in &shared.workers { wt::address("fifo", &worker.queue); }'''),
        before('        let limit = limited.then_some(self.own.patrol);', 'wt::note("park", in_queue as usize);'),
        site('        self.shared.ring(ring);', 'relieve'),
        before('        locked.push_woken(task).by_itself();', '''
        wt::SITE.set(if current.as_ref().unwrap().turn.polling.get().is_some() { "in-poll" }
            else if locked.queue.movable() == 0 { "first-due" } else { "more-due" });'''),
        site('        let queued = locked.give(task)?;', 'remote'),
        before('\n        count(Count::Moves, taken.len());', 'wt::note("steal", taken.len()); wt::SITE.set("redistribute");'),
        before('        let me = own.me;\n        let worker = &self.workers[me];\n        let driver = self.event_driver(me);',
               'wt::note("worker", own.me);'),
        site('            shared.offer(pile);', 'spawn'),
        before('            // What is left waits behind this turn.', 'wt::note("poll", left); wt::SITE.set("pre-poll");'),
    ])
    patch('runtime/self_wait.rs', [('    polling: Cell<', '    pub(super) polling: Cell<')])
    lookout = 'runtime/lookout.rs'
    text = (src / lookout).read_text()
    labels = iter(('leave', 'leave-owner', 'shorten', 'cover', 'stop'))
    text = re.sub(r'self.bell.notify_one\(\);', lambda m: f'wt::address("{next(labels)}", &self.bell); ' + m[0], text)
    assert not list(labels)
    (src / lookout).write_text(text)
    patch(lookout, [
        before('        let mut scratch = None;', 'wt::address("watch", bell); wt::address("gate", state);'),
        ('                gate = next;', '                gate = next; wt::address("return", bell);'),
        ('                        gate = bell.wait(gate).unwrap();',
         '                        gate = bell.wait(gate).unwrap(); wt::address("return", bell);'),
        before('                let due = gate.alarm.wait_until(regular);', 'wt::note("park", 0);'),
        before('                        gate = bell.wait(gate).unwrap();', 'wt::note("park", 0);'),
        site('                        // A sampled singleton is enough to call; theft rechecks under the queue lock.', 'patrol'),
    ])
    probe = Path('perf/baseline/src/bin/probe.rs').read_text()
    (src / 'bin').mkdir(exist_ok=True)
    (src / 'bin/wakes.rs').write_text('''
use std::{future::Future, sync::{Arc, atomic::{AtomicUsize, Ordering}}, task::Poll, thread, time::Duration};
fn main() {
    let rt = ritsu_core_proto::runtime::Builder::new(2).replacement_candidate(false).limit(100).build().unwrap();
    sleepers(100, 0, |job| rt.spawn(job).detach(), ritsu_core_proto::source::sleep);
}
''' + between(probe, 'fn sleepers<', 'fn until_closed(').replace('swap::Job', 'std::pin::Pin<Box<dyn Future<Output = ()> + Send>>'))


def futex(lines):
    active = ended = False
    calls, pending = [], {}
    for line in lines:
        tid, text = line.split(None, 1)
        if text.startswith('write(1, "WINDOW_BEGIN\\n"'):
            assert not active and not ended
            active = True
        if text.startswith('write(1, "WINDOW_END\\n"'):
            assert active
            active, ended = False, True
        if text.startswith('futex('):
            match = re.match(r'futex\((0x\w+), FUTEX_(WAIT_BITSET|WAKE)(?:_PRIVATE|\|FUTEX_CLOCK_REALTIME),', text)
            assert match and tid not in pending, text
            row = [tid, int(match[1], 16), match[2], active]
            calls.append(row)
            if '<unfinished' in text:
                pending[tid] = row
                continue
        elif text.startswith('<... futex resumed>'):
            row = pending.pop(tid)
        else:
            continue
        row.append(int(text.split(' = ')[-1].split()[0]))
    assert not pending and ended
    return calls


def report(folder, *, verbose=True):
    addresses, notifications, returns, streams = {}, defaultdict(deque), defaultdict(list), {}
    lookout = None
    for path in folder.glob('*.events'):
        events = streams[path.stem] = []
        for line in path.read_text().splitlines():
            seq, key, arg = line.split()
            seq, arg = int(seq), int(arg)
            if key in ('store', 'timerfd', 'interlock', 'fifo', 'gate', 'watch', 'private'):
                addresses[arg] = key
                if key == 'watch':
                    lookout = path.stem
            elif key == 'return':
                returns[arg].append((seq, path.stem))
            elif key == 'limited':
                raise ValueError('unexpected timed private park')
            elif key not in ('park', 'worker', 'poll', 'steal', 'due'):
                notifications[path.stem, arg].append((seq, key))
            events.append((seq, key, arg))

    def episode(tid, seq):
        stats = Counter()
        events = streams[tid]
        for i in range(bisect_right(events, (seq + 1,)), len(events)):
            _, key, arg = events[i]
            if key == 'park':
                stats['closed'] = 1
                stats['event_wait'] = arg
                break
            stats[key] += arg if key in ('steal', 'due') else 1
        return stats

    table, seen, checks = defaultdict(Counter), set(), Counter()
    hits, resumed = Counter(), Counter()
    for tid, addr, op, active, result in futex((folder / 'trace').read_text().splitlines()):
        name = addresses.get(addr, 'unmapped')
        condition = name in ('private', 'watch')
        signal = condition and op == 'WAKE'
        if signal and result == 1:
            hits[addr] += 1
        if condition and op == 'WAIT_BITSET' and result == 0:
            resumed[addr] += 1
        if signal:
            seq, site = notifications[tid, addr].popleft()
        if not active:
            continue
        checks[op] += 1
        if op != 'WAKE':
            table[name]['waits'] += 1
            continue
        assert result in (0, 1)
        if signal and tid == lookout:
            site = 'lookout-' + site
        row = table[name + ':' + site if signal else name]
        row['wake'] += 1
        row['hit'] += result
        if not signal or not result:
            continue
        # A condition has exactly one possible waiter. Its return holds the gate
        # or interlock before a second park. Neither mutex wake is a dispatch.
        index = bisect_right(returns[addr], (seq + 1,))
        resume, target = returns[addr][index]
        assert resume not in seen and target != tid and ((name == 'watch') == (target == lookout))
        seen.add(resume)
        other = episode(target, resume)
        issuer = episode(tid, seq)
        for key in ('poll', 'steal', 'due', 'remote', 'attendance', 'patrol'):
            row[key] += int(other[key] > 0)
        if site in ('first-due', 'more-due', 'pre-poll') and other['steal']:
            row['issuer_drained'] += issuer['closed']
        if not other['closed']:
            row['open'] += 1
        elif not any(other[k] for k in ('poll', 'due', 'remote', 'attendance', 'patrol')):
            row['empty'] += 1
            row['empty_to_event'] += other['event_wait']
        elif (site in ('first-due', 'more-due', 'pre-poll') and issuer['closed']
              and other['steal'] and not other['due'] and issuer['poll'] + other['steal'] <= 22):
            row['fits'] += 1
        else:
            row['uncertain'] += 1
    assert not any(notifications.values()) and lookout and hits == resumed
    assert sum(row['hit'] for k, row in table.items() if ':' in k) == len(seen)
    assert checks['WAKE'] == sum(row['wake'] for row in table.values()) > 0
    if verbose:
        print(dict(checks))
        for key, row in sorted(table.items()):
            print(key, {k: n for k, n in row.items() if n})
    if 'unmapped' in table:
        raise ValueError('unmapped futex: reject this trace')
    return table


if __name__ == '__main__':
    if sys.argv[1] == 'report':
        report(Path(sys.argv[2]))
    else:
        prepare(Path(sys.argv[1]))
