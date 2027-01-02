"""Change src/duty.rs of the prototype to wrong rules. The proof has to refuse each one."""
from pathlib import Path
import runpy

ROOT = Path(__file__).resolve().parents[1]
CRATE = ROOT / "crates/ritsu-core-proto"
refuse = runpy.run_path(str(ROOT / "scripts/wrong_rules.py"))["refuse"]

RELIEVE = """        if self.watched && self.marks.counted(me) == 0 {
            let deep = self.marks.deep(me);
            if deep != 0 {
                sleeper.note(Note::Relieves);
                if let Some(ring) = self.marks.relieve(me, deep.trailing_zeros() as usize) {
                    sleeper.ring(self.marks.find(ring));
                }
            }
        }
"""
REST = """        if self.marks.is_resting(me) {
            if let Some(resting) = self.marks.take_resting(me) {
                if let Some(ring) = self.marks.relieve(me, resting) {
                    sleeper.ring(self.marks.find(ring));
                }
            }
        }
"""
CLEAR = "        self.marks.clear_asleep(me);\n"
# The first three are like the versions that were in use before the proof.
WRONG = [
    ("nobody hands the limit on", RELIEVE, ""),
    ("only a worker that slept hands its duties on", """            self.rest(me, sleeper);
        }
        // Also after finding work at once.
        self.leave(me, sleeper);
""", """            self.rest(me, sleeper);
            self.leave(me, sleeper);
        }
"""),
    ("the last limit is given up for a moment", "            let left = self.leave_unless_last(me);\n", """            self.marks.uncount(me);
            let left = self.marks.counted(me) > 0;
            if !left {
                self.marks.count(me);
            }
"""),
    ("the last limit can be given up", "while seen > 1 {", "while seen > 0 {"),
    ("the watcher that rests is not told", REST, ""),
    ("the duties are handed on before the bit is cleared", CLEAR + REST + RELIEVE, REST + RELIEVE + CLEAR),
    ("a sleeper without a limit has no bit", "            self.marks.set_deep(me);\n            // A watcher", "            // A watcher"),
    ("the watcher is not looked for again after the bit", "let watched = self.marks.is_watched(me);", "let watched = true;"),
    ("a limit is not counted", "            self.marks.count(me);\n", ""),
    ("the count goes before the duty of the watcher", """                self.marks.end_watch(me);
                self.marks.uncount(me);
""", """                self.marks.uncount(me);
                self.marks.end_watch(me);
"""),
    ("the watcher keeps its number after it left", "                self.marks.end_watch(me);\n", ""),
    ("the watcher rests without a second look", "if self.marks.are_asleep(self.all, me) {", "if true {"),
    ("the watcher rests before it says so", "                self.marks.set_resting(me);\n", ""),
    ("the watcher rests although one is awake", "let all = u64::MAX >> (MOST - workers);", "let all = u64::MAX >> (MOST - workers) >> 1;"),
    ("a sleeper sleeps on although it could not leave", """            if left {
                self.park(me, sleeper, false);
            }
""", "            self.park(me, sleeper, false);\n"),
    ("a sleeper looks before its bit is set", """        self.enter(me);
        // Everything queued before the bit was visible is seen here.
        if !sleeper.ends() && !sleeper.has_work(me) && !self.others_wait(me, sleeper) {
""", """        let found = sleeper.has_work(me);
        self.enter(me);
        if !found {
"""),
    ("a worker sleeps although it found work", "!sleeper.ends() && !sleeper.has_work(me) && !self.others_wait(me, sleeper)", "!sleeper.ends() && !self.others_wait(me, sleeper)"),
    ("a worker sleeps again without a look", "if watched && self.is_over(me, sleeper) {", "if watched && false {"),
    ("the watcher sleeps again without a look", """                if self.is_over(me, sleeper) {
                    return;
                }
""", ""),
    ("a worker that ends sleeps without a look", """        if !sleeper.has_work(me) {
            self.park(me, sleeper, false);
        }
        self.leave""", """        self.park(me, sleeper, false);
        self.leave"""),
    ("a worker beyond the last is woken", "self.marks.aim(asleep.trailing_zeros() as usize)", "self.marks.aim(1 + asleep.trailing_zeros() as usize)"),
    ("a worker counts as searching while it sleeps", "        self.marks.set_asleep(me);\n        self.found(me);\n", "        self.marks.set_asleep(me);\n"),
    ("a worker stops to search before its bit is set", "        self.marks.set_asleep(me);\n        self.found(me);\n", "        self.found(me);\n        self.marks.set_asleep(me);\n"),
    ("a new source is ignored", "self.marks.is_used(by) && !self.marks.is_waited_for(by)", "false"),
    ("a new source is noticed only while somebody waits", "&& !self.marks.is_waited_for(by)", "&& self.marks.is_waited_for(by)"),
    ("a call for events ends without a look at the sleepers", "        if self.marks.is_searched(by) {\n", "        if true {\n"),
    ("a call for events gives up although somebody sleeps", "            if asleep == 0 {\n", "            if asleep != 1 {\n"),
    ("a worker takes the role without a look at the sources", "self.marks.has_use(me) && !self.marks.is_taken(me)", "!self.marks.is_taken(me)"),
    ("a worker parks before it writes down where", """        self.marks.make_bed(me, in_queue);
        let waited = self.marks.try_park(me);
""", """        let waited = self.marks.try_park(me);
        self.marks.make_bed(me, in_queue);
"""),
    ("a worker writes down the wrong place", "self.marks.make_bed(me, in_queue);", "self.marks.make_bed(me, false);"),
    ("a worker waits although its token was set", "        if waited {\n", "        if true {\n"),
    ("the role ends before the token is taken", """        let woken = self.marks.take_token(me);
        if in_queue {
            self.marks.end_role(me);
""", """        if in_queue {
            self.marks.end_role(me);
        }
        let woken = self.marks.take_token(me);
        if in_queue {
"""),
    ("the role is kept after the wait", "        if in_queue {\n            self.marks.end_role(me);\n", "        if in_queue {\n"),
    ("the token is not taken", "let woken = self.marks.take_token(me);", "let woken = false;"),
    ("a worker sleeps without a look at the offers", " && !self.others_wait(me, sleeper) {", " {"),
    ("a worker looks at the offers before its bit is set", """        self.enter(me);
        // Everything queued before the bit was visible is seen here.
        if !sleeper.ends() && !sleeper.has_work(me) && !self.others_wait(me, sleeper) {
""", """        let others = self.others_wait(me, sleeper);
        self.enter(me);
        if !sleeper.ends() && !sleeper.has_work(me) && !others {
"""),
    ("a worker skips a queue with an offer", "            offers &= offers - 1;\n", "            offers &= offers - 1;\n            offers &= offers - (offers > 0) as u64;\n"),
    ("a worker believes an offer to be over without a look", "            if sleeper.waits_at(me, peer) {\n", "            if peer > 0 && sleeper.waits_at(me, peer) {\n"),
    ("spare work is shown by nothing", """            Err(pile) => Some(self.marks.offer(pile)),
""", """            Err(_) => None,
"""),
    ("no look into the queue after the look at the others", "        sleeper.patrol(me);\n        sleeper.has_work(me)\n", "        sleeper.patrol(me);\n        false\n"),
    ("wakers are called before the watch is handed on", "                sleeper.keep(waited);\n", "                sleeper.deliver(me, waited);\n"),
    ("a worker calls wakers and then leaves its sleep", """        // Also after finding work at once.
        self.leave(me, sleeper);
        self.deliver(me, sleeper);
""", """        // Also after finding work at once.
        self.deliver(me, sleeper);
        self.leave(me, sleeper);
"""),
    ("a worker that ends calls wakers and then leaves its sleep", """            self.park(me, sleeper, false);
        }
        self.leave(me, sleeper);
        self.deliver(me, sleeper);
""", """            self.park(me, sleeper, false);
        }
        self.deliver(me, sleeper);
        self.leave(me, sleeper);
"""),
    ("a worker whose bit was taken sleeps on", "        sleeper.has_work(me) || !self.marks.sees_bit(me) || sleeper.ends()", "        sleeper.has_work(me) || sleeper.ends()"),
]


def check_pushes():
    """Tasks are added to a queue in one place, which says so to the caller."""
    text = (CRATE / "src/runtime.rs").read_text()
    begin = text.index("impl Locked<'_> {")
    end = text.index("\n}\n", begin)
    outside = text[:begin] + text[end:]
    for adds in ("Queued::at(", "queue.movable.push", "queue.movable.extend", "queue.pinned.push", "queue.latest.replace",
                 "queue.push", "queue.enqueue(", "queue.give(", "queue.keep(", "queue.hand(", "queue.haul("):
        if adds in outside:
            raise SystemExit(f"runtime.rs adds a task outside of Locked: {adds}")


def check_delivery():
    """Pin the glue between the checked steps, including the two system endpoints."""
    cuts = {
        "runtime.rs": [
            "fn ends(&mut self) -> bool { self.shared.phase.now().leave_park(self.current.may_tell()) }",
            "fn stop_polling(&self) { self.phase.raise(Stage::Stopping); self.refuse(); }",
            "fn close(&self) { self.stop_polling(); self.phase.raise(Stage::Ending); self.unpark_all(); }",
            "let stage = self.phase.now(); if !stage.stops_polling() { self.tell_pinned_gone(current); return false; } "
            "if stage == Stage::Stopping { self.close(); } true",
            "if !self.phase.seems_open() && self.has_to_end(current) { again = next; break; }",
            "shared.lookout.enter(); Self { shared, current, own, }",
            "Asleep::new(self, current, own); self.driver.duty.sleep(place, &mut sleeper);",
            "Asleep::new(self, current, own); self.driver.duty.sleep_at_end(place, &mut sleeper);",
            "self.shared.lookout.leave(); self.own.kept.take()",
            "self.lookout.stop(); self.exits.announce(self.driver.close());",
            "let start = start % count; (start..count).chain(0..start)",
            "for worker in distribution(start, count) { "
            "match self.give(worker, task) { Ok(()) => return, Err(back) => task = back, } "
            "} self.exits.destroy(task);",
            "if group.is_empty() || self.hand(peer, group) { return; } let mut locked = self.workers[me].lock(); "
            "debug_assert!(!locked.queue.closed); locked.keep(group);",
            "let taken = locked.queue.take_half(self.haul); locked.has_offer(&self.driver.duty); drop(locked); "
            "count(Count::Moves, taken.len()); let mut own = self.workers[thief].lock(); own.haul(taken);",
            "let mut locked = self.workers[worker].lock(); let queued = locked.give(task)?; "
            "let movable = locked.queue.movable(); self.tell(queued.after_unlock(locked), movable); Ok(())",
            "let Some(queued) = locked.hand(group) else { return false; }; count(Count::Pushed, moved); "
            "let movable = locked.queue.movable(); self.tell(queued.after_unlock(locked), movable); true",
            "let queued = queued.after_unlock(locked); if here { queued.by_itself(); shared.offer(pile); } "
            "else { shared.tell(queued, movable); }",
            "locked.has_offer(&self.driver.duty) || locked.queue.len() > 0",
            "let found = self.queue.movable() > 0; if !found { "
            "duty.withdraw(Empty::seen(self.worker.number, &mut self.queue)); } found",
            "let pile = match self.driver.duty.tell(queued) { Ok(call) => { self.driver.wake(call);",
        ],
        "runtime/lookout.rs": [
            "if adaptive { elapsed.as_millis().min(u8::MAX.into()) as u8 } else { u8::MAX }",
            "let mut state = runtime_lock!(&self.state, LookoutGate); if state.leave() { #[cfg(feature = \"counters\")] "
            "crate::metrics::add(68, 1); self.bell.notify_one(); }",
            "let mut state = runtime_lock!(&self.state, LookoutGate); state.stop(); self.bell.notify_one();",
            "let mut first = true; let mut cadence = Cadence::new(true); let adaptive = lookout_watches(self.watch); "
            "let mut gate = runtime_lock!(state, LookoutGate); let mut start = Instant::now(); loop { "
            "let interval = Duration::from_millis(cadence.millis()); while !gate.stopped { "
            "let left = interval.saturating_sub(start.elapsed()); if left.is_zero() { break; } "
            '#[cfg(feature = "runtime-debug")] locks::condvar_park(Class::LookoutGate); '
            'gate = bell.wait_timeout(gate, left).unwrap().0; '
            '#[cfg(feature = "runtime-debug")] locks::condvar_acquire(Class::LookoutGate); '
            '#[cfg(feature = "counters")] '
            "crate::metrics::Lookout::Wake.record(); } start = Instant::now(); "
            "for (turn, worker) in now.iter_mut().zip(&self.workers) { "
            "*turn = worker.turns.load(Relaxed); } let action = gate.look(&before, &now); "
            '#[cfg(feature = "counters")] if action != Action::Stop { crate::metrics::Lookout::Look.record(); } '
            "let mut help = 0u64; let mut retry = false; match action { Action::Stop => return, Action::Rest => { "
            '#[cfg(feature = "counters")] crate::metrics::Lookout::Rest.record(); '
            'cadence.sampled(false, false, FAST_LOOKS); while gate.resting { '
            '#[cfg(feature = "runtime-debug")] locks::condvar_park(Class::LookoutGate); '
            'gate = bell.wait(gate).unwrap(); '
            '#[cfg(feature = "runtime-debug")] locks::condvar_acquire(Class::LookoutGate); '
            '#[cfg(feature = "counters")] crate::metrics::Lookout::Wake.record(); } '
            "cadence.after_rest(rested(adaptive, start.elapsed())); first = true; "
            "std::mem::swap(&mut before, &mut now); start = Instant::now(); continue; } "
            "Action::Wait if adaptive && gate.sleepers > 0 && gate.sleepers < now.len() => { "
            "let asleep = self.driver.duty.sleepers(); for worker in &self.workers { let w = worker.number; "
            "let bit = 1 << w; let available = asleep & bit == 0 && worker.movable.load(Relaxed) != 0; "
            "match waiting_work(before[w], now[w], available) { Work::Help => help |= bit, "
            "Work::Retry => retry = true, Work::None => {} }",
            "let worker = offers.trailing_zeros() as usize; offers &= offers - 1; "
            "self.offer(Pile::behind(worker, 1)); } self.driver.attend(None); gate = runtime_lock!(state, LookoutGate);",
            'std::mem::swap(&mut before, &mut now); #[cfg(feature = "counters")] { '
            "if help != 0 { crate::metrics::Lookout::Find.record(); } "
            "if retry { crate::metrics::Lookout::Retry.record(); } } "
            "cadence.sampled(help != 0, retry, FAST_LOOKS); first = false;",
            "Action::Collect if !first && self.driver.duty.is_used() => { "
            "let batch = scratch.get_or_insert_with(|| Scratch::new(self.batch)); "
            "let _wakers = self.driver.rescue(batch); drop(gate); "
            '#[cfg(feature = "runtime-debug")] batch.deliver_traced(); '
            '#[cfg(not(feature = "runtime-debug"))] task::deliver(_wakers);',
        ],
        "driver.rs": [
            '''self.collect(scratch);
            #[cfg(feature = "runtime-debug")] scratch.deliver_traced();
            #[cfg(not(feature = "runtime-debug"))] crate::task::deliver(&mut scratch.wakers);''',
            '''#[cfg(feature = "runtime-debug")] pub(crate) fn deliver_traced(&mut self) {
                use crate::debug::{self, Event};
                if self.observed_readiness {
                    let _source = debug::from(Event::Readiness, 0);
                    debug::event(Event::Readiness);
                    for waker in self.wakers.drain(..self.readiness_wakes) { crate::task::call(waker); }
                }
                if !self.wakers.is_empty() {
                    let _source = debug::from(Event::Timer, 0);
                    debug::event(Event::Timer);
                    crate::task::deliver(&mut self.wakers);
                }
            }''',
        ],
        "marks.rs": [
            "token::arm(&mut &self.asleep, me.worker);", "token::sees(&self.asleep, me.worker)",
            "seats: (0..workers).map(|_| Seat::new()).collect(),",
            "token::take(&mut &Seat::at(&self.seats, me.worker).token)",
            "Seat::parked(&self.seats, worker)",
            "sleep::tell(&mut &self.asleep, queued)", "self.set_token(wake.worker)",
            "sleep::set_token(&mut &Seat::at(&self.seats, worker).token, worker)",
            "sleep::make_bed(&mut &Seat::at(&self.seats, me.worker).in_queue, in_queue);",
            "token::try_park(&mut &Seat::at(&self.seats, me.worker).token)",
            "sleep::find(&Seat::at(&self.seats, ring.worker).in_queue, ring)",
            "fn waiter(&self) -> usize { self.role.load(SeqCst) }",
            "self.offered.0.fetch_and(!(1 << empty.worker), SeqCst);",
            "mark_add(&mut &self.used); (Use(()), Attend(()))",
            "fn remove(&self, _one: Use) { mark_sub(&mut &self.used); }",
            "fn try_role(&self, me: &mut Me) -> bool { mark_claim(&mut &self.role, me.worker) }",
            "fn end_role(&self, _me: &mut Me) { mark_clear(&mut &self.role); }",
            "fn try_watch(&self, me: &mut Me) -> bool { mark_claim(&mut &self.watcher, me.worker) }",
            "fn end_watch(&self, _me: &mut Me) { mark_clear(&mut &self.watcher); }",
            "fn clear_asleep(&self, me: &mut Me) { mark_clear_bit(&mut &self.asleep, me.worker); }",
            "fn stay_awake(&self, me: &mut Me) { mark_clear_bit(&mut &self.asleep, me.worker); }",
            "fn set_deep(&self, me: &mut Me) { mark_set_bit(&mut &self.deep, me.worker); }",
            "fn clear_deep(&self, me: &mut Me) { mark_clear_bit(&mut &self.deep, me.worker); }",
            "fn count(&self, _me: &mut Me) { mark_add(&mut &self.limited); }",
            "fn uncount(&self, _me: &mut Me) { mark_sub(&mut &self.limited); }",
            "fn try_uncount(&self, seen: usize, _me: &mut Me) -> Result<usize, usize> { mark_try_sub(&mut &self.limited, seen) }",
            "fn set_resting(&self, me: &mut Me) { mark_rest(&mut &self.resting, me.worker); }",
            "fn clear_resting(&self, _me: &mut Me) { mark_clear(&mut &self.resting); }",
            "fn take_resting(&self, _me: &mut Me) -> Option<usize> { mark_take_rest(&mut &self.resting) }",
            "fn aim(&self, worker: usize) -> Aim { mark_set_bit(&mut &self.searching, worker); Aim { worker } }",
            "fn stop_search(&self, worker: usize) { mark_clear_bit(&mut &self.searching, worker); }",
            "fn clear_searching(&self, me: &mut Me) { mark_clear_bit(&mut &self.searching, me.worker); }",
        ],
        "duty.rs": ["match self.marks.wake(wake) { Some(ring) => Some(self.marks.find(ring)), None => None, }"],
        "timers.rs": ["fn first(&self) -> Option<Instant> { deadline::first(self.begin, &self.stores) }"],
        "sys/alarm.rs": ["let mut current = self.0.lock().unwrap(); let Some(due) = first() else { return; }; "
                         "arm::update(&mut current, due, time::now(), set);"],
        "driver.rs": [
            "let (alarm, first) = self.timers.add(current, due, waker, || { let (one, attend) = self.duty.add(); "
            "by = Some(attend); one }); if self.bells.is_empty() { if first && current.is_none() { self.queue.notify(); } "
            "return alarm; } if let Some(waiter) = crate::timers::deadline::hasten(first, current, || self.duty.waiter()) "
            "{ if !self.queue.set_alarm(|| self.timers.first()) { self.unpark(waiter); } } if by.is_some() { self.attend(by); }",
            "self.queue .wait(raw, events, false, || self.timers.first(), limit);",
            "fn wake(&self, call: Wake) { if let Some(ring) = self.duty.wake(call) { self.ring(ring); } }",
            "fn ring(&self, ring: RingAt) { if ring.in_queue { self.queue.notify(); } "
            "else { self.bells[ring.worker].0.ring(); } }",
        ],
    }
    for file, paths in cuts.items():
        lines = (CRATE / "src" / file).read_text().splitlines()
        source = " ".join(" ".join(line.partition("//")[0] for line in lines).split())
        for path in paths:
            if source.count(path) != 1:
                raise SystemExit(f"review the delivery path in {file}: {path}")


def main():
    check_pushes()
    check_delivery()
    # The rules and the shared memory do not change, and proofs/watch.rs is checked on its own.
    files = ("crates", "ritsu-core-proto/src/duty.rs", "ritsu-core-proto/proofs/watch.rs")
    also = ("ritsu-core-proto/src/runtime/queue.rs", "ritsu-core-proto/src/publication.rs",
            "verus-memory/proofs/support/std_specs.rs")
    refuse(*files, [("a timer reads the wrong holder", "role.checked_sub(1)", "role.checked_sub(2)")],
           "--verify-only-module", "duty", "--verify-function", "*waiter", also=also,
           expected=("postcondition not satisfied",))
    refuse(*files, WRONG, "--verify-only-module", "duty", also=also)


if __name__ == "__main__":
    main()
