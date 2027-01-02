"""Reject wrong TLS transfers, scheduler marks, and wake/credit handoffs."""
from wrong_rules import ROOT, refuse


def check(path, *cuts):
    source = ROOT / "crates" / path
    if not source.is_file() and path.startswith("ritsu-core-proto/src/"):
        source = ROOT / "crates/ritsu/src/core" / path.removeprefix("ritsu-core-proto/src/")
    lines = source.read_text().splitlines()
    source = "".join(" ".join(line.partition("//")[0] for line in lines).split())
    for cut in cuts:
        if source.count("".join(cut.split())) != 1:
            raise SystemExit(f"review {path}: {cut}")
    print(f"Checked {len(cuts)} adapter cuts in {path}")


def adapters(core, tls):
    check(core + "src/closing.rs",
          "raise_phase(&mut &self.0, to);", "decode(self.0.load(SeqCst))",
          "let mut waiting = this.bell.0.lock().unwrap(); if !advance(this.rolls, &mut this.passed) { let old = waiting.register(&mut this.number, waker); drop(waiting); discard(old); return Poll::Pending; } Poll::Ready(())",
          "let old = self.bell.0.lock().unwrap().withdraw(number); discard(old);",
          "if toll.0 { self.wake(); }", "let wakers = self.0.lock().unwrap().detach(); wakers.into_values().for_each(call);",
          "self.leaving.lock().unwrap().destroying.push(own); let _registration = Registration(self); drop(task);",
          "self.scan(last, most, T::clone)",
          "if is_last(&leaving.workers, workers) { drop(leaving); last(); leaving = self.leaving.lock().unwrap(); } leaving.workers.push(worker);",
          "let left = workers.iter().filter(|one| !leaving.workers.contains(one)); let left: Vec<_> = left.copied().collect(); (left.is_empty(), left)")
    check(core + "src/driver.rs",
          "self.closed.store(true, SeqCst); let sources: Vec<_>",
          "self.timers.take_all(&mut wakers); for source in sources",
          "source.set(&event, &mut wakers); } wakers.into_iter().collect()")
    check(core + "src/runtime.rs",
          "let (slot,count) = closing::pin_member(&mut self.pinned_live.borrow_mut(), self.pinned_count.get(), task.reference(),); self.pinned_count.set(count); task.header().slot.store(slot, Relaxed);",
          "let (reference,count) = closing::unpin_member(&mut self.pinned_live.borrow_mut(), self.pinned_count.get(), place,); self.pinned_count.set(count); reference",
          "let toll = closing::retirement_toll(&mut locked.queue.roll, done); drop(locked); self.forgotten(forgotten); toll.into_iter().for_each(|toll| self.bell.ring(toll));",
          "let start = start % count; (start..count).chain(0..start)",
          "for worker in distribution(start, count) { match self.give(worker, task) { Ok(()) => return, Err(back) => task = back, } }",
          "self.exits.destroy(task);",
          "self.exits.leave(me, self.workers.len(), || { #[cfg(any(not(ritsu_model), feature = \"adaptive-lookout\"))] self.lookout.stop(); self.exits.announce(self.close_events()); }); if let Some(left) = current.ended.take() { drop(current.home.forget(left)); }",
          "self.phase.raise(Stage::Refusing); closing::refuse(self, &self.bell); if let Some(seats) = &self.seats { self.exits.announce(seats.close()); }",
          "let drivers = if self.owns_events() { &self.shards } else { std::slice::from_ref(&self.driver) }; drivers.iter().map(Arc::as_ref)",
          "self.event_drivers().fold(Later::default(), |later, driver| later.and(driver.close()))",
          "self.worker.movable.store(self.queue.movable(), Relaxed); self.worker.queued.store(self.queue.len(), Relaxed);",
          "if !self.threads.is_empty() { self.spawner.shared().close(); self.finish(None); }",
          "let shared = &homes[0].shared; if !shared.owns_events() { shared.turn.fetch_add(1, Relaxed); } Ok(shared.registration(None, socket))",
          "if !self.owns_events() { return (self.driver.clone(), worker); }",
          "let next = || self.next_source.fetch_add(1, Relaxed) % self.shards.len(); let shard = if socket { next() } else { worker.unwrap_or_else(next) }; (self.shards[shard].clone(), (worker == Some(shard)).then_some(0),)",
          "let reference = task.reference(); let worker = &shared.workers[home.worker]; let mut locked = worker.lock(); let slot = match locked.queue.roll.admit(reference, kind)",
          "task.header().slot.store(slot, Relaxed); shared.probe.gained(); #[cfg(feature = \"metric-times\")] task.header().stamp.publish(); let queued = locked.push(task);",
          "self.unlist(retired); later", "let left = Left(place, retired);",
          "(roll.end(), roll.portion(None, PORTION))", "portion.into_iter().for_each(|(_, task)| task.abort()); if !more { break; } portion = worker.lock().queue.roll.portion(Some(last), PORTION);",
          "live.into_iter().for_each(Reference::abort);", "let (next, done) = locked.queue.retire_one(current.pop_pinned(), current.pinned_count.get());",
          "Some(task) => { budget::reset(); drop(task); } None if done => break,",
          "budget::reset(); drop(again);",
          "let left = locked.queue.movable(); drop(locked); self.offer(Pile::behind(me, left)); self.deliver(own);",
          "let is_inside = self.own_worker().is_some() || self.spawner.shared().exits.destroys_here(); let workers = self.finish(deadline); let shared = self.spawner.shared(); if workers.is_empty() { if is_inside { return Ok(()); } closing::wait(shared, &shared.bell, deadline); } closing::account(shared, &workers).map_err(|tasks| Stuck::new(workers, tasks, shared))",
          "let others = (0..self.threads.len()).filter(|&worker| Some(worker) != own); let stuck = shared.exits.workers(&others.collect::<Vec<_>>(), deadline);",
          "if !stuck.is_empty() { shared.lookout.stop(); shared.exits.announce(shared.close_events()); }",
          "let next = self.shared().turn.fetch_add(1, Relaxed) % self.0.len(); &self.0[next]",
          "own.stuck &= !(1 << peer);", "own.stuck |= 1 << peer;")
    check(core + "src/marks.rs",
          "self.offered.0.fetch_or(1 << pile.worker, SeqCst);",
          "self.offered.0.fetch_and(!(1 << empty.worker), SeqCst);")
    check(core + "src/source.rs", "self.shared.store(true, Relaxed); self.get_ref()")
    check(core + "src/task/word.rs",
          "Change::Set(bits) => self.bits.fetch_or(bits, SeqCst)",
          "Change::Clear(bits) => self.bits.fetch_and(!bits, SeqCst)",
          "Change::Add(bits) => self.bits.fetch_add(bits, SeqCst)",
          "let new = state::word_after(state::word_change(op), old); self.bits.compare_exchange_weak(old, new, SeqCst, SeqCst)")
    check(core + "src/task.rs", "match self.cells.wait(side, same, clone)",
          '''fn notify(&self) -> bool {
              #[cfg(feature = "runtime-debug")] return self.debug.wake(|| self.cells.wake());
              #[cfg(not(feature = "runtime-debug"))] self.cells.wake()
          }''',
          "fn wake(self: Arc<Self>) { if self.notify() { H::schedule(Runnable(Some(self))); } }",
          "fn wake_by_ref(self: &Arc<Self>) { if self.notify() { H::schedule(Runnable(Some(self.clone()))); } }",
          "if self.cells.abort() { H::schedule(Runnable(Some(self))); }",
          "let (mut running, cancel) = self.cells.begin(); if cancel { self.finish(running, Err(self.header.aborted())); return None; }",
          '''Ok(Poll::Pending) => {
              #[cfg(feature = "runtime-debug")] let kept = turn.pending(|| running.pause());
              #[cfg(not(feature = "runtime-debug"))] let kept = running.pause();
              return kept.then(|| Runnable(Some(self)));
          }''',
          "if let Some(task) = self.0.take() { task.cancel(); }",
          "let (running, _) = self.cells.begin(); self.finish(running, Err(self.header.aborted()));",
          "let store = |retired| later = self.header.finished(retired); let (waker, stage) = running.end(Stage::Output(result), store);",
          "fn clear_future(&mut self) { self.with(|stage| *stage = Stage::Empty); }",
          "let destroyed = catch_unwind(AssertUnwindSafe(|| running.clear_future()));",
          "let polled = catch_unwind(AssertUnwindSafe(|| running.poll_future(&mut context)));",
          '''#[cfg(feature = "runtime-debug")] let result = runtime_lock!(&self.0, TaskCell).take();
             #[cfg(not(feature = "runtime-debug"))] let result = self.0.lock().unwrap().take();
             Poll::Ready(result.unwrap_or(Err(JoinError::Cancelled)))''')
    check(core + "src/lib.rs", 'let guard = crate::debug::locks::lock($mutex, crate::debug::locks::Class::$class, false, || {});',
          'let guard = $mutex.lock().unwrap(); guard')
    check("ritsu/src/core/mod.rs", 'let guard = crate::debug::locks::lock($mutex, crate::debug::locks::Class::$class, false, || {});',
          'let guard = $mutex.lock().unwrap(); guard')
    check(core + "src/term.rs",
          "let mut state = self.state.lock().unwrap(); self.over.store(true, SeqCst); state.detach()",
          "let state = self.state.lock().unwrap(); let behind = last.map_or(Unbounded, Excluded); let members = state.members.range((behind, Unbounded)).take(most);")
    check(core + "src/timers.rs", "self.slot.store(value, SeqCst);", "let first = store.read_first();")
    check(core + "src/sys/alarm.rs",
          "let mut current = self.0.lock().unwrap(); let Some(due) = first() else { return; }; arm::update(&mut current, due, time::now(), set);")
    check(core + "src/metrics.rs",
          "block.2[at].store(sample_word::complete(pair, ns), Relaxed);",
          "let [previous, publisher, runnable, poll] = sample_word::fields(pair);")
    check("ritsu/src/runtime.rs", "self.0[id / WORD].fetch_or(1 << (id % WORD), Ordering::SeqCst);",
          "let bit = 1 << (id % WORD); self.0[id / WORD].fetch_and(!bit, Ordering::SeqCst) & bit != 0")
    check(tls + "src/stream.rs",
          "self.push(cx, Side::Read); if let Poll::Ready(result) = fill(cx) { return Poll::Ready(result); } if self.sender")
    check(tls + "src/stream/poll.rs", "self.0.shared.session.lock().unwrap().take(dst)",
          "if let Some(error) = deferred { self.deferred = Some(error); }")
    check(tls + "src/stream/wakers.rs",
          "let sides = fanout::detach(&mut self.sides.lock().unwrap()); fanout::deliver(sides, None, &mut Callback);",
          "self.woken.store(true, Ordering::Release); self.wake_all();")


def main():
    post = ("postcondition not satisfied",)
    core = "ritsu-core-proto/"
    tls = "ritsu-tls/"
    adapters(core, tls)
    check(tls + "src/stream/loan.rs",
          "let (old, notify) = turn::leave_turn(next, waiting, self.side); drop(home); drop(old); wake(notify);",
          "turn::return_loan(stream, &mut self.stream, next, waiting, holder, self.side); drop(home); drop(prior); drop(old); wake(notify);",
          "turn::await_read(home.reads, seen, &mut home.paused, waker); drop(home); drop(old);",
          "turn::await_peer(waiting, holder, side, waker); drop(home); drop(old);",
          "let paused = turn::finish_read(reads, paused); drop(home); wake(paused);")
    check(core + "src/park.rs",
          "while !consume_wake(&mut woken) { woken = self.bell.wait(woken).unwrap(); }",
          "let first = offer_wake(&mut self.woken.lock().unwrap()); if first { self.bell.notify_one(); }")
    check(core + "src/room.rs",
          "self.0.fetch_or(0, AcqRel)",
          "stock_word::debit(self.change(stock_word::debit)).is_some()",
          "self.change(|word| Some(stock_word::clear(word, stopped)))",
          "if let Some(stock) = self.stock.as_ref().filter(|_| stopped) { if !self.is_stopped(state) { for part in &stock.parts { part.0.fetch_and(RESTART, AcqRel); } } }",
          "while let Some(new) = next(word) { match self.0.compare_exchange(word, new, AcqRel, Acquire) { Ok(_) => break, Err(now) => word = now, } }",
          "let found = self.collect(); if found > 0 { return found; }",
          "if now.iter().all(|word| word & UNITS == 0) { if before.as_ref() == Some(&now) { return 0; } before = Some(now); }",
          "while state.free < units { match stock.collect_or_prove() { 0 => return false, found => state.free += found, } }",
          "let (wake, old) = room.leave(number, units); pending.extend(wake);",
          "next = pending.pop_front();",
          "if cache_credit(&mut &stock.parts[part].0, 1, Some(2 * stock.batch as u64)) { Later::default() } else { self.settle(part) }",
          "let units = self.stock().parts[part].clear(stopped); self.serve(state, units + 1)",
          "if credit != 0 && !cache_credit(&mut &stock.parts[part].0, credit, None) { state.free += credit as usize; } true")
    refuse("crates", tls + "src/stream/turn.rs", tls + "proofs/split_wake.rs", [
        ("abandon an entitled waiter", "Some(owner) if owner == side", "Some(owner) if owner != side"),
        ("do not return the stream", "exchange(stream, exchange(loan, None))", "exchange(stream, None)"),
        ("return the turn to the wrong side", "*next = Some(opposite);", "*next = Some(side);"),
        ("miss a completed read", "if reads != seen {\n        (true", "if reads == seen {\n        (true"),
        ("observe own waiter rather than peer", "match waiting[1 - side]", "match waiting[side]"),
        ("leave the write paused after a read", "exchange(paused, None)\n}", "None\n}"),
    ], "--verify-only-module", "turn", also=(tls + "src/stream/fanout.rs",), expected=post)
    refuse("crates", "ritsu/src/core/mark_steps.rs", core + "proofs/scheduler_marks.rs", [
        ("steal a held role or watcher", "compare_exchange(0, worker + 1", "compare_exchange(worker, worker + 1"),
        ("retain a released role, watcher or rest", "word.store(0, SeqCst)", "word.store(1, SeqCst)"),
        ("encode the wrong resting worker", "word.store(worker + 1, SeqCst)", "word.store(worker, SeqCst)"),
        ("retain a claimed rest", "word.swap(0, SeqCst)", "word.swap(1, SeqCst)"),
        ("forget a scheduler credit", "word.fetch_add(1, SeqCst)", "word.fetch_add(0, SeqCst)"),
        ("forget a scheduler debit", "word.fetch_sub(1, SeqCst)", "word.fetch_sub(0, SeqCst)"),
        ("leave the limited count unchanged on CAS success", "compare_exchange(seen, seen - 1", "compare_exchange(seen, seen"),
        ("mark unrelated workers", "fetch_or(1 << worker, SeqCst)", "fetch_or(u64::MAX, SeqCst)"),
        ("clear unrelated workers", "fetch_and(!(1 << worker), SeqCst)", "fetch_and(0, SeqCst)"),
    ], "--verify-only-module", "mark_steps", expected=post)
    refuse("crates", "ritsu/src/core/park_token.rs", core + "proofs/foreign_park.rs", [
        ("forget an unpark before park", "*woken = true;", "*woken = false;"),
        ("skip the first ring", "    !was\n", "    was\n"),
        ("reuse a consumed wake", "*woken = false;", "*woken = true;"),
    ], "--verify-only-module", "park_token", also=("verus-async/proofs/shared/work.rs",), expected=post)
    refuse("crates", "ritsu/src/core/room/stock_word.rs", core + "proofs/stock_credit.rs", [
        ("drop the low field credit", "word.compare_exchange(seen, next, AcqRel, Acquire)",
         "word.compare_exchange(seen, seen, AcqRel, Acquire)"),
        ("drop the return stamp", "Some(_) => prior_stamp + 1", "Some(_) => prior_stamp"),
        ("ignore the return spill threshold", "Some(limit) if low >= limit => return false,", ""),
        ("allow a credit into a stopped part", "if seen & STOPPED != 0 || credit", "if credit"),
        ("reuse a stale capacity observation", "word.compare_exchange(seen, next, AcqRel, Acquire)",
         "word.compare_exchange(next, next, AcqRel, Acquire)"),
    ], "--verify-only-module", "stock_word", also=("verus-async/proofs/shared/work.rs",), expected=post)
    # Moving a field can fail the local bit-vector assertion's supplied premises
    # before the verifier reaches the exported postcondition.
    field_failure = (*post, "requires not satisfied", "assertion failed")
    refuse("crates", "ritsu/src/core/room/stock_word.rs", core + "proofs/stock_credit.rs", [
        ("permit the stock carry into the stop bit (0395)", "credit > UNITS - low {", "credit > UNITS - low + 1 {"),
        ("borrow from the return stamp on debit", "Some(word - 1)", "Some(word.wrapping_sub(2))"),
        ("drop the return stamp on clear", "let new = (word & !0xffff_ffffu64) | mark;", "let new = mark;"),
        ("clear the stamp on restart", "const RESTART: u64 = !STOPPED;", "const RESTART: u64 = UNITS;"),
    ], also=("verus-async/proofs/shared/work.rs",), expected=field_failure)
    refuse("crates", core + "src/metrics/word.rs", core + "proofs/packed_words.rs", [
        ("overlap the publisher and previous worker", "((publisher & 127) << 7) | (us << 14);",
         "((publisher & 127) << 6) | (us << 14);"),
        ("overlap the two durations", "let pair = (1u64 << 63) | route | (us << 38);",
         "let pair = (1u64 << 63) | route | (us << 37);"),
        ("read poll time from the runnable field", "(pair >> 38) & MAX_US,\n    ]", "(pair >> 14) & MAX_US,\n    ]"),
    ], expected=field_failure)


if __name__ == "__main__":
    main()
