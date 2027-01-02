#!/usr/bin/env python3
"""Check production bodies through the native-effect adapters in the proof templates."""
from pathlib import Path
import argparse
import os
import subprocess
import tempfile

from rust_source import Source, blank, close
from wrong_rules import REFUSED, ROOT

CRATE = ROOT / "crates/ritsu-core-proto"
MIXED_ARM = """Action::Wait
                    if adaptive && gate.clock.sleepers > 0 && gate.clock.sleepers < now.len() =>
                {"""


def replace(text, before, after):
    if text.count(before) != 1:
        raise ValueError(f"review the projection of {before!r}")
    return text.replace(before, after)


def source_path(file):
    path = CRATE / "src" / file
    return path if path.is_file() else ROOT / "crates/ritsu/src/core" / file


def block(file, signature):
    path = source_path(file)
    text = path.read_text()
    source = Source(path)
    matches = [(begin, end) for _, start, begin, end, _ in source.functions
               if " ".join(text[start:begin].split()) == signature]
    if len(matches) != 1:
        raise ValueError(f"expected one body for {file}: {signature}")
    begin, end = matches[0]
    return text[begin:end].replace("crate::moving_core::", "crate::")


def group_after(text, head):
    if text.count(head) != 1 or not head.endswith("{"):
        raise ValueError(f"review the boundary at {head!r}")
    start = text.index(head) + len(head) - 1
    return text[start + 1:close(blank(text), start) - 1]


def verify(kind, parts, controls):
    layout = (CRATE / "proofs/support" / f"link_{kind}.rs").read_text()
    for name, code in parts.items():
        layout = replace(layout, "/* " + name + " */", code)
    with tempfile.TemporaryDirectory(dir=ROOT / ".tools") as folder:
        folder = Path(folder)
        (folder / "crates").symlink_to(ROOT / "crates", target_is_directory=True)
        path = folder / f"link_{kind}.rs"
        verus = os.getenv("VERUS", ".tools/verus-x86-linux/verus")
        path.write_text(layout)
        subprocess.run([verus, path], check=True)
        for name, before, after in controls:
            path.write_text(replace(layout, before, after))
            result = subprocess.run([verus, path], text=True, stdout=subprocess.PIPE,
                                    stderr=subprocess.STDOUT)
            if result.returncode != 1 or "verification results::" not in result.stdout or not any(
                    message in result.stdout for message in REFUSED):
                raise SystemExit(f"not refused: {name}\n{result.stdout}")
            print(f"Rejected: {name}", flush=True)


def watch():
    look = block("runtime/lookout.rs", "fn keep_watch(&self)")
    owned = group_after(look, "Action::Wait | Action::Collect if owned => {")
    mixed = group_after(look, MIXED_ARM)
    mixed_step = group_after(mixed, "for worker in &self.workers {")
    config = (CRATE / "src/runtime.rs").read_text()
    builder = "let (duty, places) = Duty::new("
    if config.count(builder) != 1:
        raise ValueError("review the candidate's Duty construction")
    args = config[config.index(builder) + len(builder):].split(");", 1)[0]
    watched = replace(args, "self.workers,", "").strip().removesuffix(",")
    watched = replace(replace(watched, "lookout_watches(self.watch)", "lookout_watches(watch, adaptive)"),
                      "self.watch", "watch")
    mode = replace(block("runtime.rs", "fn lookout_watches(watch: Option<Duration>) -> bool"),
                   'cfg!(feature = "adaptive-lookout")', "adaptive")
    # Keep the real loop index and wake mask. One projected iteration returns
    # on `continue`; the caller holds the gate and supplies the selected driver.
    step = group_after(owned, "for (w, driver) in self.shards.iter().enumerate() {")
    if step.count("continue;") != 2:
        raise ValueError("review the per-owner continuation boundaries")
    step = step.replace("continue;", "return (help, retry, driver.requested);")
    has_work = block("runtime.rs", "fn has_work(&self, me: usize) -> bool")
    has_work = replace(replace(has_work, "&self.workers[me]", "&mut self.workers[me]"),
                       "&self.driver.duty", "&mut self.driver.duty")
    parts = {
        "HAS_WORK": has_work,
        "HAS_OFFER": block("runtime.rs", "fn has_offer(&mut self, duty: &Duty) -> bool"),
        "PILE": block("runtime.rs", "fn pile(&self) -> Pile"),
        "GROWN": block("marks.rs", "fn grown(worker: usize, movable: usize) -> Self"),
        "BEHIND": block("marks.rs", "fn behind(worker: usize, movable: usize) -> Self"),
        "WATCHED": "{" + watched + "}",
        "LOOKOUT_MODE": mode,
        "MIXED": replace(mixed_step, "let bit = 1 << w;",
                         "let bit = 1 << w; assert(0u64 | bit == bit) by(bit_vector);"),
        "OWNED_LOOP": replace(replace(step,
            "let batch = scratch.get_or_insert_with(|| Scratch::new(self.batch));\n"
            "                            driver.rescue(batch);", "driver.rescue();"),
            "let bit = 1 << w;", "let bit = 1 << w; assert(0u64 | bit == bit) by(bit_vector);"),
    }
    work = block("runtime.rs", "fn work<const SWEEP: bool>(&self, current: &Current, own: &mut Own, place: &mut Me)")
    no_task = group_after(work, "let Some(task) = next else {")
    search_head = "if !self.search(place, &mut own.stolen) {"
    before_park = group_after(no_task, search_head)
    park_call = "self.driver.duty.sleep(place, &mut sleeper);"
    if before_park.count(park_call) != 1:
        raise ValueError("review the ordinary shared park after search")
    # duty-proof checks this distinct post-poll wait against the live timer claim.
    own_wait = group_after(work, "if current.turn.owes_wait() {")
    if own_wait.count(park_call) != 1 or work.count(park_call) != 2:
        raise ValueError("review the claimed post-poll wait separately from search")
    parts["BEFORE_PARK"] = search_head.replace("self.search(place, &mut own.stolen)", "search(&mut checked, found)") + " park = true; }"
    if owned.count("let asleep = parked_owners.load(Relaxed);") != 1:
        raise ValueError("review the owner mask observation")
    sample = ("for (turn, worker) in now.iter_mut().zip(&self.workers) { *turn = worker.turns.load(Relaxed); } "
              "if gate.alarm.pending() { gate.clock.quiet = false; } let action = gate.clock.look(&before, &now);")
    if " ".join(blank(look).split()).count(sample) != 1 or look.count("std::mem::swap(&mut before, &mut now);") != 2:
        raise ValueError("review the mapping of worker words to the two sample arrays")
    for name, lock in [("lock", "Locks, Count::Contended"), ("lock_for_push", "Pushes, Count::PushesContended")]:
        held = " ".join(block("runtime.rs", f"fn {name}(&self) -> Locked<'_>").split())
        if held != "{ Locked { queue: lock_counted(&self.queue, Count::" + lock + "), worker: self, } }":
            raise ValueError(f"review the worker and its guard in {name}")
    verify("watch", parts, [
        ("apply the watched-duty theorem to the adaptive candidate", "&& !lookout_watches(watch, adaptive)", "&& true"),
        ("withdraw while this queue still holds a movable task", "if !found {", "if true {"),
        ("miss pinned work queued under the worker lock", " || locked.queue.len() > 0", ""),
        ("withdraw the wrong worker's offer", "Empty::seen(self.worker.number,", "Empty::seen(0,"),
        ("offer another worker's pile", "Pile::grown(self.worker.number,", "Pile::grown(0,"),
        ("count a lone freshly queued task as spare", "let spare = movable >= 2;", "let spare = movable >= 1;"),
        ("ignore the owner already parked", "if asleep & bit != 0 {", "if false {"),
        ("treat the first sample as a confirmation", "if first || before[w] != now[w] {", "if before[w] != now[w] {"),
        ("skip the eligible singleton", "if movable {\n                            help |= bit;", "if false {\n                            help |= bit;"),
        ("forget rescue of a used queue", "driver.rescue();", "let _ = &driver;"),
        ("help a sleeper in the mixed shared sample", "let available = asleep & bit == 0 &&", "let available ="),
        ("park without a search", "if !search(&mut checked, found) {", "if !found {"),
        ("treat the first changed shared sample as a confirming look",
         "if help != 0 { return (1, help); }", "if true { return (1, help); }"),
    ])


def patrol():
    order = block("runtime.rs", "fn others(&self, me: usize) -> impl Iterator<Item = usize>")
    prefix = "(1..count).map(move |offset| "
    head, at = order.split(prefix)
    if " ".join(head.split()) != "{ let count = self.workers.len();" or not at.rstrip().endswith(")\n    }"):
        raise ValueError("review the cyclic iterator range")
    cyclic = at.rstrip().removesuffix("\n    }").removesuffix(")")
    body = block("runtime.rs", "fn patrol(&self, own: &mut Own, now: Instant, idle: bool) -> bool")
    scan = "for peer in self.others(own.me) {"
    prefix = " ".join(blank(body.split(scan, 1)[0]).split())
    if prefix != "{ let Some(watch) = self.watch else { return false; }; own.patrol = later(now, watch);":
        raise ValueError("review the enabled patrol path to the scan")
    step = group_after(body, scan)
    step = replace(step, "self.driver.duty.is_asleep(peer)", "asleep[peer]")
    step = replace(step, "continue;", "assert(offset < end); offset += 1; continue;")
    step = replace(step, "count(Count::Reads, 1);", "")
    step = replace(step, "let turns = self.workers[peer].turns.load(Relaxed);", "let sample = turns[peer];")
    step = replace(step, "let stuck = patrol::note_turn(&mut own.seen[peer], turns);", """
            let mut previous = seen[peer];
            let stuck = patrol::note_turn(&mut previous, sample);
            seen.set(peer, previous);""")
    step = replace(step, "self.steal(own.me, peer, &mut own.stolen);", "if offset == end { return true; }")
    step = replace(step, "if self.level {\n                    self.level(own.me, peer);\n                }\n                break;", """
                proof {
                    prime_row(old(seen)@, turns@, me as int, end as nat, offset as int);
                    assert(seen@ =~= old(seen)@.update(peer as int, Some(sample)));
                }
                return false;""")
    verify("patrol", {"CYCLIC": cyclic, "PATROL": step}, [
        ("start all patrols at worker zero", cyclic, "offset - 1"),
        ("stop at an unchanged peer", "if !stuck && !idle {", "if stuck && !idle {"),
        ("attempt without a confirming visit", "if stuck || idle {", "if true {"),
        ("ignore the budget reset at a handoff", "ensures failed_looks(intervals) <= (m + 1) * (d + 1)",
         "ensures failed_looks(intervals) <= d + 1"),
    ])


def patrol_due():
    runtime = (CRATE / "src/runtime.rs").read_text()
    stride = runtime.split("const READ_CLOCK: u32 = ")[1].split(";", 1)[0]
    work = block("runtime.rs", "fn work<const SWEEP: bool>(&self, current: &Current, own: &mut Own, place: &mut Me)")
    clock_head = "if used || (!owned && turn.is_multiple_of(READ_CLOCK)) {"
    clock = group_after(work, clock_head)
    busy_head = "if !owned && now >= own.patrol {"
    busy = group_after(clock, busy_head)
    busy = replace(busy, "count(Count::Looks, usize::from(self.watch.is_some()));", "")
    busy = replace(busy, "self.patrol(own, now, false);", "attempt = true;")
    before_patrol = blank(clock.split(busy_head, 1)[0])
    if not " ".join(before_patrol.split()).startswith("let now = sys::time::now();") or any(
            word.rstrip(";") in ("return", "continue", "break") for word in before_patrol.split()):
        raise ValueError("review the busy clock read and path to patrol")
    turn_step = "loop { turn = turn.wrapping_add(1); worker.turns.store(turn, Relaxed); turns += 1;"
    if " ".join(blank(work).split()).count(turn_step) != 1:
        raise ValueError("review the clock-read turn counter")
    busy = (clock_head.replace("turn.is_multiple_of(READ_CLOCK)", "turn % READ_CLOCK == 0")
            + busy_head.replace("own.patrol", "due") + busy + "}}")
    sleep = group_after(work, "if !self.search(place, &mut own.stolen) {")
    nap_head = "if !owned && patrol::after_nap(looked, own.patrol) {"
    nap = group_after(sleep, nap_head)
    if " ".join(blank(sleep).split()).count("self.driver.duty.sleep(place, &mut sleeper); } (turns, looked) = (0, sys::time::now()); " + nap_head) != 1:
        raise ValueError("review the clock read after shared sleep")
    nap = replace(nap, "lookout_watches(self.watch)", "adaptive")
    nap = replace(nap, "count(Count::Looks, usize::from(idle && self.watch.is_some()));", "")
    nap = replace(nap, "self.patrol(own, looked, idle);", "called = Some(idle);")
    nap = nap_head.replace("looked, own.patrol", "now, deadline") + nap + "}"
    verify("patrol_due", {"READ_CLOCK": stride, "BUSY": busy, "NAP": nap}, [
        ("move the deadline without patrolling as before 81da5387", "called = Some(idle);",
         "if adaptive { deadline = now.saturating_add(1); } else { called = Some(idle); }"),
        ("turn off the busy patrol", "attempt = true;", "attempt = false;"),
    ])


def help_claim():
    runtime = "runtime.rs"
    offer = block(runtime, "fn offer(&self, pile: Pile)")
    # The model starts after Duty publishes the pile and supplies the returned token.
    call = replace(offer, "let mut need: Option<Attend> = self.driver.duty.offer(pile);", "")
    call = replace(call, "count(Count::Calls, 1);", "")
    wake = block(runtime, "fn wake(&self, call: crate::marks::Wake)")
    ring = block(runtime, "fn ring(&self, ring: RingAt)")
    route = "{ if self.owns_events() { self.event_driver(ring.worker).interrupt(); } else { self.driver.ring(ring); } }"
    if " ".join(ring.split()) != route:
        raise ValueError("review the shared ring route to the driver")
    look = block("runtime/lookout.rs", "fn keep_watch(&self)")
    mixed = group_after(look, MIXED_ARM)
    publish = ("drop(gate); let mut offers = help; while offers != 0 { let worker = offers.trailing_zeros() as usize; "
               "offers &= offers - 1; self.offer(Pile::behind(worker, 1)); }")
    if " ".join(blank(mixed).split()).count(publish) != 1:
        raise ValueError("review the confirmed queue's handoff to Duty")
    clear = block("marks.rs", "fn clear_searching(&self, me: &mut Me)")
    if " ".join(clear.split()) != "{ mark_clear_bit(&mut &self.searching, me.worker); }":
        raise ValueError("review the scope of the search release")
    work = block(runtime, "fn work<const SWEEP: bool>(&self, current: &Current, own: &mut Own, place: &mut Me)")
    retire = block(runtime, "fn retire<const SWEEP: bool>(&self, current: &Current, own: &mut Own, place: &mut Me)")
    release = "self.driver.duty.found(place); self.driver.attend_if_calling();"
    normal = "}; " + release + " self.offer(Pile::behind(me, left));"
    retirement = "{ let me = own.me; let worker = &self.workers[me]; " + release
    if " ".join(blank(work).split()).count(normal) != 1 or not " ".join(blank(retire).split()).startswith(retirement):
        raise ValueError("review the local-work and retirement releases")
    verify("help_claim", {"CALL": call, "WAKE": wake,
                          "FOUND": block("duty.rs", "fn found(&self, me: &mut Me)")}, [
        ("forget a selected wake request", "self.wake(call);", "let _ = call;"),
        ("ring even when the token did not replace a park", "self.driver.duty.wake(call)", "Some(call.0)"),
        ("retain the claim after taking other work", "self.marks.clear_searching(me);", "let _ = me;"),
    ])


def stock():
    room = "room.rs"
    change = block(room, "fn change(&self, next: impl Fn(u64) -> Option<u64>) -> u64")
    if not change.rstrip().endswith("word\n    }"):
        raise ValueError("review the success exit of Part::change")
    change = replace(change, "Ok(_) => break,", "Ok(_) => return word,")
    change = replace(change, "\n        word\n    }", "\n    }")
    change = replace(change, "while let Some(new) = next(word) {", """loop
        invariant self.0.sample == old(self).0.sample,
            word == next_input(self.0.sample,self.0.calls@),
            chained(self.0.sample,self.0.calls@), attempts(next,self.0.calls@),
            forall|i: int| 0 <= i < self.0.calls@.len() ==> !(#[trigger] self.0.calls@[i]).wins(),
            forall|value: u64| next.requires((value,)),
        {
            let Some(new) = next(word) else { return word; };
            let ghost prior = self.0.calls@;""")
    change = replace(change, "match self.0.compare_exchange(word, new, AcqRel, Acquire) {", """let result = self.0.compare_exchange(word, new, AcqRel, Acquire);
            proof {
                let a = self.0.calls@.last();
                assert(self.0.calls@ =~= prior.push(a));
                appended(self.0.sample, prior, a, next);
            }
            match result {""")
    refund = block(room, "fn give_back_at(&self, part: usize) -> Later")
    refund = replace(replace(refund, "let stock = self.stock();", "let stock = &mut self.stock;"),
                     "&mut &stock.parts[part].0", "&mut stock.parts[part].0")
    settle = block(room, "fn settle(&self, part: usize) -> Later")
    settle = replace(settle, "let state = self.state.lock().unwrap();", "let state = self.stopped;")
    settle = replace(replace(settle, "self.stock().parts", "self.stock.parts"),
                     "self.serve(state,", "self.serve(part, state,")
    parts = {
        "CHANGE": change,
        "TAKE": block(room, "fn take(&self) -> bool"),
        "CLEAR": replace(replace(block(room, "fn clear(&self, stopped: bool) -> usize"),
            "|word| Some(stock_word::clear(word, stopped))",
            "|word: u64| -> (out: Option<u64>) ensures out.is_some(), out.unwrap() & UNITS == 0\n"
            "                { Some(stock_word::clear(word, stopped)) }"),
            "(before & UNITS) as usize", "proof { low_range(before); } (before & UNITS) as usize"),
        "REFUND": refund,
        "SETTLE": settle,
        "SEAT": block("seat.rs", "fn at(seats: &[Self], worker: usize) -> &Self"),
        "BED": block("sleep.rs", "fn find(bed: Bed<'_>, ring: Ring) -> RingAt"),
        "ROUTE": block("marks.rs", "fn find(&self, ring: Ring) -> RingAt"),
    }
    verify("stock", parts, [
        ("report a refused CAS as a debit", "Err(now) => word = now,", "Err(now) => return word,"),
        ("retain the expected word instead of the failed CAS predecessor", "Err(now) => word = now,", "Err(now) => { let _ = now; },"),
        ("test the proposed word rather than the checked predecessor", "self.0.compare_exchange(word, new,", "self.0.compare_exchange(new, new,"),
        ("cache a return in the wrong part", "cache_credit(&mut stock.parts[part].0,", "cache_credit(&mut stock.parts[0].0,"),
        ("settle a mismatched part", "self.settle(part)", "self.settle(0)"),
        ("lose the uncached unit", "self.serve(part, state, units + 1)", "self.serve(part, state, units)"),
        ("route a ring from a different seat's bed", "Seat::at(&self.seats, ring.worker)", "Seat::at(&self.seats, 0)"),
    ])


def timers():
    # Both branches acquire the same waiting mutex; debug only observes contention.
    lock_body = block("timers.rs", "fn lock(&self) -> sync::MutexGuard<'_, Waiting<U, Waker>>")
    expected = '''{
        #[cfg(all(feature = "runtime-debug", not(test), not(ritsu_core_model)))]
        return crate::debug::locks::lock(
            &self.waiting, crate::debug::locks::Class::TimerStore, false, || {},
        );
        #[cfg(not(all(feature = "runtime-debug", not(test), not(ritsu_core_model))))]
        self.waiting.lock().unwrap()
    }'''
    if "".join(blank(lock_body).split()) != "".join(blank(expected).split()):
        raise ValueError("review the timer store lock adapter")
    deadline = source_path("timers/deadline.rs").read_text()
    # A proof slot has the native word and its separate store identity. Only
    # the specification's spelling of the projected sample changes here.
    deadline = deadline.replace(".sample", ".sample()")
    publication = block("timers.rs", "fn publication<'a>(&self, store: &'a Store<U>) -> Publication<'a>")
    publication = replace(publication, "slot: &store.first,", "slot: &store.first, value: store.first.word,")
    add = block("timers.rs", "fn add( &self, current: Option<usize>, due: Instant, waker: Waker, take: impl FnOnce() -> U, ) -> (Alarm, bool)")
    add = replace(add, "let mut waiting = store.lock();", "let waiting = &store.waiting;")
    add = replace(add, "waiting.add(due, waker, take,", "waiting.add(due,")
    driver = block("driver.rs", "fn alarm(&self, current: Option<usize>, due: Instant, waker: Waker) -> Alarm")
    head = """let mut by = None;
        let (alarm, first) = self.timers.add(current, due, waker, || {
            let (one, attend) = self.duty.add();
            by = Some(attend);
            one
        });"""
    driver = replace(replace(driver, head, ""), "crate::timers::deadline::hasten", "deadline::hasten")
    driver = replace(driver, "|| self.duty.waiter()", "|| -> (role: Option<usize>) ensures\n"
        "            role == if self.duty.marks.role == 0 { None } else { Some((self.duty.marks.role - 1) as usize) },\n"
        "            { self.duty.waiter() }")
    driver = replace(driver, "self.queue.set_alarm(|| self.timers.first())", "self.queue.set_alarm(&self.timers, now)")
    # This cut ends after the queue rearm. Lookout enrollment is a separate
    # obligation exercised by local_alarm_cover.py and the alarm park tests.
    driver = replace(driver, """#[cfg(feature = "replacement-candidate")]
        let deferred = current.is_some() && crate::runtime::defer_alarm(self, &waker);""", "")
    driver = replace(driver, """#[cfg(any(not(ritsu_model), feature = "adaptive-lookout"))]
        if let Some(lookout) = &self.alarm_lookout {
            #[cfg(feature = "replacement-candidate")]
            if deferred {
                return alarm;
            } else if first && current.is_none() {
                // An outside registrar cannot take the event role on its next turn.
                self.attend(by);
                lookout.enroll_alarm(due, || {});
                return alarm;
            } else if !first && crate::runtime::deferred_here() {
                // Only this turn can have deferred an earlier minimum of this store.
                self.cover_first();
            }
            if first {
                lookout.enroll_alarm(due, || self.attend(by));
            }
            return alarm;
        }
        // Without a lookout deadline, keep the original route to a worker.
        if by.is_some() {
            self.attend(by);
        }""", "")
    waiter = replace(block("duty.rs", "fn waiter(&self) -> Option<usize>"),
                     "#[cfg(verus_only)]\n        proof_with! { Tracked(held) }", "")
    recheck = block("sys/alarm.rs", "fn update( &self, first: impl FnOnce() -> Option<Instant>, set: impl FnOnce(Instant, Duration), )")
    lock = "let mut current = self.0.lock().unwrap();"
    if recheck.find(lock) >= recheck.find("first()"):
        raise ValueError("review the fresh timer scan under the alarm lock")
    recheck = replace(recheck, lock, "let current = &mut self.target;")
    recheck = replace(recheck, "first()", "first.first()")
    recheck = replace(recheck, "arm::update(&mut current, due, time::now(), set);",
                      "arm::update(current, due, now, |_: Instant, _: Duration| ());")
    set_alarm = block("sys/epoll.rs", "fn set_alarm(&self, first: impl FnOnce() -> Option<Instant>) -> bool")
    set_alarm = replace(set_alarm, ".update(first, |_, left| go_off_after(timer, left));", ".update(first, now);")
    due_entry = block("timers.rs", "fn take_due(&self, wakers: &mut Vec<Waker>, end: impl FnMut(U))")
    if " ".join(due_entry.split()) != "{ self.take(wakers, end, false); }":
        raise ValueError("review the unbounded timer scan entry")
    scan = block("timers.rs", "fn take(&self, wakers: &mut Vec<Waker>, mut end: impl FnMut(U), gated: bool)")
    due = group_after(scan, "for store in &self.stores {")
    if due.count("continue;") != 2:
        raise ValueError("review the per-store continuation boundaries")
    due = replace(due.replace("continue;", "return false;"),
                  "let now = *now.get_or_insert_with(sys::time::now);", "let now = clock;")
    due = replace(due, "let mut waiting = store.lock();", "let waiting = &store.waiting;")
    # The existing visit proof is for the unbounded entry. The gated prefix
    # has a distinct store contract and the 33-key timers_loom control.
    due = replace(due, """let one = if gated {
                let one =
                    waiting.fire_prefix(now, wakers, &mut self.publication(store), GATE_BATCH);
                drop(waiting);
                one
            } else {
                detach::detach(waiting, now, wakers, &mut self.publication(store))
            };
            one.map(&mut end);""", "detach::detach(waiting, now, wakers, &mut self.publication(store));")
    parts = {
        "DEADLINE": deadline,
        "READ_FIRST": block("timers.rs", "fn read_first(&self) -> u64"),
        "PUBLICATION": publication,
        "ADD": add,
        "FIRST": block("timers.rs", "fn first(&self) -> Option<Instant>"),
        "ROLE_WORD": block("marks.rs", "fn waiter(&self) -> usize"),
        "WAITER": waiter,
        "DRIVER": driver,
        "RECHECK": recheck,
        "SET_ALARM": set_alarm,
        "KQUEUE": block("sys/kqueue.rs", "fn set_alarm(&self, _: impl FnOnce() -> Option<Instant>) -> bool"),
        "TAKE_DUE": due,
    }
    verify("timers", parts, [
        ("publish the inserted timer in another slot", "waiting.add(due, &mut self.publication(store))",
         "waiting.add(due, &mut self.publication(&self.stores[0]))"),
        ("use a different publication at the store recheck", "detach::detach(waiting, now, wakers, &mut self.publication(store))",
         "detach::detach(waiting, now, wakers, &mut self.publication(&self.stores[0]))"),
        ("skip a finite due slot", "if !deadline::possibly_due(self.begin, first, now) {", "if true {"),
        ("return the wrong timer store", "Alarm { key, store: index }", "Alarm { key, store: 0 }"),
        ("read a different role", "self.role.load(SeqCst)", "0"),
        ("skip the new store minimum if another hint is earlier (0337)",
         "deadline::hasten(first, current,", "deadline::hasten(first && self.timers.first() == Some(due), current,"),
        ("replace the alarm recheck with a cached miss", "let Some(due) = first.first() else {", "let Some(due) = None else {"),
        ("discard the timer token when the alarm cannot move", "self.unpark(waiter);", "let _ = waiter;"),
    ])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    cuts = {"watch": watch, "patrol": patrol, "patrol-due": patrol_due,
            "help-claim": help_claim, "stock": stock, "timers": timers}
    parser.add_argument("cuts", choices=cuts, nargs="*", default=None)
    options = parser.parse_args()
    for cut in options.cuts or cuts:
        cuts[cut]()
