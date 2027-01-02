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
            "let parks = if std::thread::available_parallelism().is_ok_and(|n| self.workers > n.get()) {",
            "if sweep { shared.work::<true>(&current, &mut own, &mut me); shared.retire::<true>(&current, &mut own, &mut me); } "
            "else { shared.work::<false>(&current, &mut own, &mut me); shared.retire::<false>(&current, &mut own, &mut me); }",
            "let used = (SWEEP && owned) || driver.duty.is_used(); "
            "if used || (!owned && turn.is_multiple_of(READ_CLOCK)) { let now = sys::time::now();",
            "if !owned && now >= own.patrol { count(Count::Looks, usize::from(self.watch.is_some())); "
            "self.patrol(own, now, false); }",
            'let in_queue = in_queue || self.shared.owns_events(); #[cfg(feature = "replacement-candidate")] '
            'self.current.turn.transfer(driver, in_queue);',
            'if current.turn.owes_wait() { if let Some(left) = current.ended.take() { current.ended.set(Some(left)); } '
            'else if again.is_none() { let mut sleeper = Asleep::<SWEEP>::new(self, current, own); '
            'self.driver.duty.sleep(place, &mut sleeper); (turns, looked) = (0, sys::time::now()); '
            'if patrol::after_nap(looked, own.patrol) { self.patrol(own, looked, false); } } current.turn.transfer(driver, false); }',
            "let index = if self.shared.owns_events() { me } else { 0 }; driver.wait_private(&self.shared.parks[index], limit, scratch);",
            "fn stop_polling(&self) { self.phase.raise(Stage::Stopping); self.refuse(); }",
            "fn close(&self) { self.stop_polling(); self.phase.raise(Stage::Ending); self.unpark_all(); }",
            "let stage = self.phase.now(); if !stage.stops_polling() { self.tell_pinned_gone(current); return false; } "
            "if stage == Stage::Stopping { self.close(); } true",
            "if !self.phase.seems_open() && self.has_to_end(current) { again = next; break; }",
            "if shared.owns_events() { shared.lookout.enter_owner(own.me); } else { shared.lookout.enter(); } Self { shared, current, own, }",
            "Asleep::new(self, current, own); if owned { self.driver.duty.sleep_owned(place, &mut sleeper, false); } "
            "else { self.driver.duty.sleep(place, &mut sleeper); } (turns, looked) = (0, sys::time::now()); "
            "if !owned && patrol::after_nap(looked, own.patrol) { let idle = !lookout_watches(self.watch); "
            "count(Count::Looks, usize::from(idle && self.watch.is_some())); self.patrol(own, looked, idle); } } continue;",
            "own.patrol = later(now, watch); for peer in self.others(own.me) { if self.driver.duty.is_asleep(peer) { continue; } "
            "count(Count::Reads, 1); let turns = self.workers[peer].turns.load(Relaxed); "
            "let stuck = patrol::note_turn(&mut own.seen[peer], turns); "
            "if stuck || idle { self.steal(own.me, peer, &mut own.stolen); }",
            "Asleep::new(self, current, own); if self.owns_events() { self.driver.duty.sleep_owned(place, &mut sleeper, true); } "
            "else { self.driver.duty.sleep_at_end(place, &mut sleeper); }",
            "let (duty, places) = Duty::new( self.workers, !owned && self.watch.is_some() && !lookout_watches(self.watch), );",
            "if self.shared.owns_events() { self.shared.lookout.leave_owner(self.own.me); } "
            "else { self.shared.lookout.leave(); } self.own.kept.take()",
            "self.lookout.stop(); self.exits.announce(self.close_events());",
            "self.event_drivers() .fold(Later::default(), |later, driver| later.and(driver.close()))",
            "let start = start % count; (start..count).chain(0..start)",
            "for worker in distribution(start, count) { "
            "match self.give(worker, task) { Ok(()) => return, Err(back) => task = back, } "
            "} self.exits.destroy(task);",
            "if group.is_empty() || self.hand(peer, group) { return; } let mut locked = self.workers[me].lock(); "
            "debug_assert!(!locked.queue.closed); locked.keep(group);",
            "taken.reserve(self.haul.min(HAUL)); loop { let mut locked = self.workers[victim].lock(); "
            "if !locked.has_offer(&self.driver.duty) { return false; } let half = locked.queue.half(self.haul); "
            "if taken.capacity() < half { drop(locked); taken.reserve(half); continue; } "
            "locked.queue.take_into(half, taken); locked.has_offer(&self.driver.duty); break; } "
            "count(Count::Moves, taken.len()); let mut own = self.workers[thief].lock(); own.keep(taken); "
            "let pile = own.pile(); drop(own); self.offer(pile);",
            "fn keep(&mut self, group: &mut Vec<Runnable<Header>>) { "
            "self.queue.keep(self.worker.number, group).by_itself(); }",
            "if self.steal(me, peer, taken) { return true; }",
            "let mut locked = self.workers[worker].lock(); let queued = locked.give(task)?; "
            "let movable = locked.queue.movable(); self.tell(queued.after_unlock(locked), movable); Ok(())",
            "let Some(queued) = locked.hand(group) else { return false; }; count(Count::Pushed, moved); "
            "let movable = locked.queue.movable(); self.tell(queued.after_unlock(locked), movable); true",
            'let queued = queued.after_unlock(locked); if here { queued.by_itself(); #[cfg(feature = "replacement-candidate")] '
            'let pile = if shared.driver.has_alarm_lookout() { Pile::behind(home.worker, movable) } '
            'else { pile }; shared.offer(pile); } '
            "else { shared.tell(queued, movable); }",
            "locked.has_offer(&self.driver.duty) || locked.queue.len() > 0",
            "let found = self.queue.movable() > 0; if !found { "
            "duty.withdraw(Empty::seen(self.worker.number, &mut self.queue)); } found",
            "let pile = match self.driver.duty.tell(queued) { Ok(call) => { self.wake(call);",
            "if let Some(ring) = self.driver.duty.wake(call) { self.ring(ring); }",
            # The callback's own queue offer is paid after unlocking, before the next waker.
            'let offer = self.driver.has_alarm_lookout() && !current.as_ref().is_some_and(|c| c.turn.direct(&task)); '
            'locked.push_woken(task).by_itself(); let pile = locked.pile(); #[cfg(feature = "replacement-candidate")] '
            'let pile = if offer { Pile::behind(here, locked.queue.movable()) } '
            'else { pile }; drop(locked); '
            "if let Some(current) = current { current .woken .set(current.woken.get().map(|count| count + 1)); } self.offer(pile);",
            "fn offer(&self, pile: Pile) { let mut need: Option<Attend> = self.driver.duty.offer(pile); "
            "if need.is_some() { if let Some(call) = self.driver.duty.call(&mut need) { count(Count::Calls, 1); self.wake(call); } } }",
            "fn deliver(&self, own: &mut Own) { self.measure(); if self.owns_events() || self.spread == Spread::Own { "
            "self.event_driver(own.me).deliver(&mut own.scratch); return; } let current = current().expect(\"only a worker delivers\"); "
            "current.woken.set(Some(0)); self.driver.deliver(&mut own.scratch); "
            "if let Some(woken @ 1..) = current.woken.take() { self.place(own, woken); } }",
            "self.driver.duty.found(place); self.driver.attend_if_calling(); self.offer(Pile::behind(me, left)); budget::reset();",
            "let Some(task) = next else { if !self.search(place, &mut own.stolen) {",
            "if self.owns_events() { self.event_driver(ring.worker).interrupt(); } else { self.driver.ring(ring); }",
        ],
        "runtime/self_wait.rs": [
            'if self.deferred.take() && !in_queue { driver.cover_first(); }',
            'self.direct.get() == Some(task.wake_data()) && self.polling.get().is_none()',
            'let direct = match batch { [w] if c.turn.known(w) => Some(w.data()), _ => None, };',
            'self.table .get() .is_some_and(|table| std::ptr::eq(table, waker.vtable()))',
            'if std::ptr::eq(driver, &*c.home.shared.driver) && worker.queued.load(Relaxed) == 0 '
            '&& worker.pinned.load(Relaxed) == 0 && c.turn.polling.get() == Some(waker.data()) && c.turn.known(waker) '
            '{ c.turn.deferred.set(true); return true; }',
        ],
        "runtime/lookout.rs": [
            "use crate::sys::{ sync::{atomic::AtomicU64, Condvar}, time::now as watch_now, };",
            "#[cfg(not(ritsu_model))] #[inline(always)] fn since(start: Instant) -> Duration { start.elapsed() }",
            # Shuttle must see the deadline across the unlocked scheduling point.
            "let due = ritsu_check::sim::Due::new(deadline); drop(gate); sys::thread::yield_now(); "
            "drop(due); state.lock().unwrap()",
            "let gate = self.lookout.state.lock().unwrap(); if gate.clock.stopped { return; } "
            "for driver in self.event_drivers() { if driver.duty.is_used() { driver.look_owned(&mut own.scratch); "
            "driver.collect(&mut own.scratch, true); } } drop(gate); let wakers = own.scratch.pending_wakers();",
            "self.measure(); self.driver.duty.found(place); self.driver.attend_if_calling();",
            "locked.push(task).by_itself(); let left = locked.queue.movable(); drop(locked); "
            "self.offer(Pile::behind(own.me, left)); id }); task::deliver(wakers);",
            "if queue.len() > 1 && queue.front().is_some_and(|t| id.is(t)) { queue.rotate_left(1); }",
            "if adaptive { elapsed.as_millis().min(u8::MAX.into()) as u8 } else { u8::MAX }",
            "let mut state = runtime_lock!(&self.state, LookoutGate); if state.clock.leave() { #[cfg(feature = \"counters\")] "
            "crate::metrics::add(68, 1); self.bell.notify_one(); }",
            "let mut state = runtime_lock!(&self.state, LookoutGate); state.alarm.leave_wait(); state.clock.stop(); self.bell.notify_one();",
            "let mut gate = runtime_lock!(&self.state, LookoutGate); if gate.alarm.covers(due) { return; } "
            "match gate.alarm.enroll(due) { Enroll::Waiting => {} Enroll::Shorten => { attend(); self.bell.notify_one(); } "
            "Enroll::Direct => { attend(); self.cover_alarm(&mut gate, due); } }",
            "let was_resting = std::mem::take(&mut gate.clock.resting); "
            "if gate.alarm.cover(due) || was_resting { self.bell.notify_one(); } gate.clock.quiet = false;",
            "let mut gate = runtime_lock!(&self.state, LookoutGate); let next = detach(); gate.alarm.end_event_wait(); "
            "if let Some(due) = next { self.cover_alarm(&mut gate, due); }",
            "runtime_lock!(&self.state, LookoutGate) .alarm .begin_event_wait();",
            "let regular = later(start, interval); while !gate.clock.stopped { let at = watch_now(); if gate.alarm.take_due(at) { "
            "gate.alarm.leave_wait(); let batch = scratch.get_or_insert_with(|| Scratch::new(self.batch)); "
            "let next = self.driver.rescue_alarms(batch); gate.alarm.follow(next); "
            "self.driver .lookout_calling(!batch.pending_wakers().is_empty()); drop(gate); "
            "task::deliver(batch.pending_wakers()); gate = runtime_lock!(state, LookoutGate); self.driver.lookout_calling(false); "
            "if watch_now() >= regular { break; } continue; }",
            "if at >= regular { break; } let due = gate.alarm.wait_until(regular); "
            '#[cfg(all(feature = "runtime-debug", not(ritsu_model)))] locks::condvar_park(Class::LookoutGate); '
            '#[cfg(not(ritsu_model))] let next = bell .wait_timeout(gate, due.saturating_duration_since(at)) .unwrap() .0; '
            '#[cfg(ritsu_model = "shuttle")] let next = wait_timeout(state, gate, due);',
            "let mut first = true; let mut cadence = Cadence::new(true); let owned = self.owns_events(); "
            "let hold = if owned { 100 } else { FAST_LOOKS }; let adaptive = lookout_watches(self.watch); "
            "let mut gate = runtime_lock!(state, LookoutGate); let mut start = watch_now(); loop { "
            "let interval = Duration::from_micros(cadence.micros()); if interval < Duration::from_millis(1) { start = watch_now(); } "
            "let regular = later(start, interval);",
            'gate = next; #[cfg(all(feature = "runtime-debug", not(ritsu_model)))] locks::condvar_acquire(Class::LookoutGate); '
            '#[cfg(feature = "counters")] '
            "crate::metrics::Lookout::Wake.record(); } gate.alarm.leave_wait(); start = watch_now(); "
            "for (turn, worker) in now.iter_mut().zip(&self.workers) { "
            "*turn = worker.turns.load(Relaxed); } if gate.alarm.pending() { gate.clock.quiet = false; } "
            "let action = gate.clock.look(&before, &now); "
            '#[cfg(feature = "counters")] if action != Action::Stop { crate::metrics::Lookout::Look.record(); } '
            "let mut help = 0u64; let mut retry = false; let mut found_io = false; "
            "match action { Action::Stop => return, Action::Rest => { "
            '#[cfg(feature = "counters")] crate::metrics::Lookout::Rest.record(); '
            "cadence.sampled(false, false, hold); while gate.clock.resting {",
            '#[cfg(all(feature = "runtime-debug", not(ritsu_model)))] locks::condvar_park(Class::LookoutGate); '
            'gate = bell.wait(gate).unwrap(); '
            '#[cfg(all(feature = "runtime-debug", not(ritsu_model)))] locks::condvar_acquire(Class::LookoutGate); '
            '#[cfg(feature = "counters")] crate::metrics::Lookout::Wake.record(); } '
            "cadence.after_rest(rested(adaptive, since(start))); first = true; "
            "std::mem::swap(&mut before, &mut now); start = watch_now(); continue; }",
            "Action::Wait if adaptive && gate.clock.sleepers > 0 && gate.clock.sleepers < now.len() => { "
            "let asleep = self.driver.duty.sleepers(); for worker in &self.workers { let w = worker.number; "
            "let bit = 1 << w; let available = asleep & bit == 0 && worker.movable.load(Relaxed) != 0; "
            "match waiting_work(before[w], now[w], available) { Work::Help => help |= bit, "
            "Work::Retry => retry = true, Work::None => {} }",
            "let worker = offers.trailing_zeros() as usize; offers &= offers - 1; "
            "self.offer(Pile::behind(worker, 1)); } gate = runtime_lock!(state, LookoutGate); "
            "if !gate.alarm.event_waiting() { self.driver.attend(None); }",
            'std::mem::swap(&mut before, &mut now); let found = help != 0 || found_io; #[cfg(feature = "counters")] { '
            "if found { crate::metrics::Lookout::Find.record(); } "
            "if retry { crate::metrics::Lookout::Retry.record(); } } "
            "cadence.sampled(found, retry, hold); first = false;",
            "Action::Wait | Action::Collect if owned => { let asleep = parked_owners.load(Relaxed);",
            "if asleep & bit != 0 { continue; }",
            "if used { let batch = scratch.get_or_insert_with(|| Scratch::new(self.batch)); driver.rescue(batch); } } drop(gate);",
            "if let Some(batch) = &mut scratch { let wakers = batch.pending_wakers(); "
            "found_io = !wakers.is_empty(); task::deliver(wakers); } gate = runtime_lock!(state, LookoutGate);",
            "Action::Collect if !first && self.driver.duty.is_used() => { "
            "let batch = scratch.get_or_insert_with(|| Scratch::new(self.batch)); "
            "let wakers = self.driver.rescue(batch); self.driver.lookout_calling(!wakers.is_empty()); drop(gate); "
            '#[cfg(feature = "runtime-debug")] batch.deliver_traced(); '
            '#[cfg(not(feature = "runtime-debug"))] task::deliver(wakers); '
            'gate = runtime_lock!(state, LookoutGate); self.driver.lookout_calling(false);',
        ],
        "runtime/alarm_look.rs": [
            "debug_assert!(!self.event_waiting); self.event_waiting = true; self.due = None;",
            "self.event_waiting || (self.next.is_some() && self.due.is_some_and(|old| old <= due))",
            "fn leave_wait(&mut self) { self.next = None; }",
            "self.due = Some(self.due.map_or(due, |old| old.min(due))); "
            "if self.next.is_some_and(|next| due < next) { self.next = Some(due); true } else { false }",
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
        "duty.rs": [
            "match self.marks.wake(wake) { Some(ring) => Some(self.marks.find(ring)), None => None, }",
            "self.marks.take_token(me); sleeper.keep(parked); } self.marks.clear_asleep(me); self.deliver(me, sleeper);",
        ],
        "timers.rs": [
            "fn first(&self) -> Option<Instant> { deadline::first(self.begin, &self.stores) }",
            "const GATE_BATCH: usize = 32;",
            "fn take_batch(&self, wakers: &mut Vec<Waker>, end: impl FnMut(U)) { self.take(wakers, end, true); }",
            "let one = if gated { let one = waiting.fire_prefix(now, wakers, &mut self.publication(store), GATE_BATCH); "
            "drop(waiting); one } else { detach::detach(waiting, now, wakers, &mut self.publication(store)) }; one.map(&mut end);",
        ],
        # src/sys/epoll.rs is the kernel boundary of the split-wait model.
        "sys/epoll.rs": [
            "for fd in std::iter::once(&self.bell).chain(&self.timer) { epoll::delete(&self.epoll, fd)?; "
            "epoll::add( &park, fd, EventData::new_u64(NOTIFY), EventFlags::IN | EventFlags::ET, )?; } "
            "epoll::add( &park, &self.epoll, EventData::new_u64(NOTIFY), EventFlags::IN, )?;",
            "let deadline = if first.is_none() || self.set_alarm(|| first) { limit } "
            "else { first.into_iter().chain(limit).min() }; self.fetch(raw, events, super::limit(false, deadline));",
        ],
        "sys/alarm.rs": ["let mut current = self.0.lock().unwrap(); let Some(due) = first() else { return; }; "
                         "arm::update(&mut current, due, time::now(), set);"],
        "driver.rs": [
            ' '.join('''#[cfg(feature = "runtime-debug")] pub(crate) fn deliver_traced(&mut self) {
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
            }'''.split()),
            "let mut driver = Self::build(Kind::Worker, 0, 0, duty)?; driver.descriptors = Some(descriptors);",
            "let (alarm, first) = self.timers.add(current, due, waker, || { let (one, attend) = self.duty.add(); "
            "by = Some(attend); one }); if self.bells.is_empty() { if first && current.is_none() { self.queue.notify(); } "
            "return alarm; } if let Some(waiter) = crate::timers::deadline::hasten(first, current, || self.duty.waiter()) "
            "{ if !self.queue.set_alarm(|| self.timers.first()) { self.unpark(waiter); } } "
            '#[cfg(any(not(ritsu_model), feature = "adaptive-lookout"))] '
            'if let Some(lookout) = &self.alarm_lookout { #[cfg(feature = "replacement-candidate")] '
            'if deferred { return alarm; } else if first && current.is_none() { self.attend(by); '
            'lookout.enroll_alarm(due, || {}); return alarm; } '
            'else if !first && crate::runtime::deferred_here() { self.cover_first(); } '
            'if first { lookout.enroll_alarm(due, || self.attend(by)); } return alarm; } '
            "if by.is_some() { self.attend(by); }",
            "fn rescue_alarms(&self, scratch: &mut Scratch) -> Option<Instant> { self.collect_timers(scratch, true); self.timers.first() }",
            "let first = || self.timers.first(); #[cfg(all(not(ritsu_model), target_os = \"linux\", feature = \"own-event-queues\"))] "
            "if self.descriptors.is_some() { self.queue.wait_owned(raw, events, first(), limit);",
            '#[cfg(any(not(ritsu_model), feature = "adaptive-lookout"))] self.begin_event_wait(); '
            'self.queue.wait(raw, events, false, first, limit); '
            '#[cfg(feature = "counters")] '
            'crate::metrics::fetched(events.len(), scratch.capacity); '
            '#[cfg(any(not(ritsu_model), feature = "adaptive-lookout"))] self.end_event_wait(scratch);',
            "self.begin_event_wait(); self.queue.wait_private(",
            "self.look_owned(scratch); self.end_event_wait(scratch);",
            "lookout.end_event_wait(|| { let first = self.timers.first(); if first.is_some_and(|due| due <= sys::time::now()) { "
            "let had_events = !scratch.events.is_empty(); self.collect(scratch, true); scratch.returned_events = had_events; "
            "self.timers.first() } else { first } });",
            "scratch.returned_events || !scratch.events.is_empty() || !scratch.wakers.is_empty() || self",
            'fn lookout_calling(&self, calling: bool) { self.lookout_calling .store(calling, sys::sync::atomic::Ordering::Release); '
            'if calling { sys::sync::atomic::fence(SeqCst); self.attend(None); } }',
            'fn attend_if_calling(&self) { if self.lookout_calling.load(SeqCst) { self.attend(None); } }',
            'fn deliver(&self, scratch: &mut Scratch) { self.collect(scratch, false); self.attend_if_calling(); '
            '#[cfg(feature = "replacement-candidate")] '
            'let _delivery = crate::runtime::delivering(&scratch.wakers); '
            '#[cfg(feature = "runtime-debug")] scratch.deliver_traced(); '
            '#[cfg(not(feature = "runtime-debug"))] crate::task::deliver(&mut scratch.wakers); }',
            'scratch.observed_readiness = scratch.returned_events || !scratch.events.is_empty(); } scratch.returned_events = false;',
            'source.set(&event, &mut scratch.wakers); } _ => {} } } '
            '#[cfg(feature = "runtime-debug")] { scratch.readiness_wakes = scratch.wakers.len(); } } self.collect_timers(scratch, gated); }',
            "self.collect(scratch, true); &mut scratch.wakers",
            "fn collect_timers(&self, scratch: &mut Scratch, gated: bool) { let end = |one| self.duty.remove(one);",
            "if gated { self.timers.take_batch(&mut scratch.wakers, end); } else { self.timers.take_due(&mut scratch.wakers, end); }",
            "fn wake(&self, call: Wake) { if let Some(ring) = self.duty.wake(call) { self.ring(ring); } }",
            "fn ring(&self, ring: RingAt) { if ring.in_queue { self.queue.notify(); } "
            "else { self.bells[ring.worker].0.ring(); } }",
        ],
    }
    runtime = (CRATE / "src/runtime.rs").read_text()
    if runtime.count("own.patrol =") != 1:
        raise SystemExit("review all writes to the patrol deadline")
    for file, paths in cuts.items():
        shared = {"marks.rs", "timers.rs", "runtime/alarm_look.rs", "runtime/self_wait.rs"}
        src = ROOT / "crates/ritsu/src/core" if file in shared else CRATE / "src"
        lines = (src / file).read_text().splitlines()
        source = " ".join(" ".join(line.partition("//")[0] for line in lines).split())
        for path in paths:
            if source.count(path) != 1:
                raise SystemExit(f"review the delivery path in {file}: {path}")


def check_public_attendance():
    core = ROOT / "crates/ritsu/src/core"
    if not (core.parent / "runtime/public.rs").exists():  # Standalone branch.
        return
    release = "self.driver.duty.found(place); self.driver.attend_if_calling();"
    cuts = {
        "driver.rs": [
            "self.collect(scratch, false); self.attend_if_calling(); let _delivery =",
            "self.lookout_calling .store(calling, sys::sync::atomic::Ordering::Release); "
            "if calling { sys::sync::atomic::fence(SeqCst); self.attend(None); }",
            "if self.lookout_calling.load(SeqCst) { self.attend(None); }",
        ],
        "runtime.rs": [
            release + " self.offer(Pile::behind(me, left)); budget::reset();",
            release + " let (toll, mut portion) =",
            "fn kept(&mut self) -> Option<bool> { self.shared.lookout.leave(); self.own.kept.take() }",
        ],
        "duty.rs": [
            "if in_queue { self.marks.end_role(me); if woken || sleeper.has_events() {",
            "if let Some(waited) = sleeper.kept() { self.found(me); sleeper.deliver(me, waited); }"
        ],
        "runtime/lookout.rs": [
            "self.driver .lookout_calling(!batch.pending_wakers().is_empty()); drop(gate); "
            "task::deliver(batch.pending_wakers()); gate = runtime_lock!(state, LookoutGate); self.driver.lookout_calling(false);",
            "self.driver.lookout_calling(!wakers.is_empty()); drop(gate); task::deliver(wakers); "
            "gate = runtime_lock!(state, LookoutGate); self.driver.lookout_calling(false);",
        ],
    }

    def check(file, source):
        for cut in cuts[file]:
            if source.count(cut) != 1:
                raise ValueError(f"review public attendance in {file}: {cut}")

    for file in cuts:
        source = " ".join(" ".join(line.partition("//")[0] for line in (core / file).read_text().splitlines()).split())
        check(file, source)
        if file == "runtime.rs":
            for boundary, cut in zip(("poll", "retirement"), cuts[file][:2], strict=True):
                removed = cut.replace(" self.driver.attend_if_calling();", "")
                try:
                    check(file, source.replace(cut, removed, 1))
                except ValueError:
                    print(f"Rejected: remove public attendance before {boundary}")
                else:
                    raise SystemExit("public attendance removal survived")


def main():
    check_pushes()
    check_delivery()
    check_public_attendance()
    refuse("crates/ritsu-core-proto", "src/runtime/patrol.rs", "proofs/nap_patrol.rs", [
        ("end a nap without looking", "    now >= deadline", "    false"),
        ("skip a nap that ends exactly at its deadline", "    now >= deadline", "    now > deadline"),
        ("forget the first observation", "*seen = Some(turn);", "*seen = None;"),
    ], expected=("postcondition not satisfied",))
    # The rules and the shared memory do not change, and proofs/watch.rs is checked on its own.
    files = ("crates", "ritsu-core-proto/src/duty.rs", "ritsu-core-proto/proofs/watch.rs")
    also = ("ritsu-core-proto/src/runtime/queue.rs", "ritsu/src/core/publication.rs",
            "verus-memory/proofs/support/std_specs.rs")
    refuse(*files, [("a timer reads the wrong holder", "role.checked_sub(1)", "role.checked_sub(2)")],
           "--verify-only-module", "duty", "--verify-function", "*waiter", also=also,
           expected=("postcondition not satisfied",))
    refuse(*files, WRONG, "--verify-only-module", "duty", also=also)


if __name__ == "__main__":
    main()
