"""Reject wrong TLS transfers, scheduler marks, and wake/credit handoffs."""
from wrong_rules import ROOT, refuse


def check(path, *cuts):
    lines = (ROOT / "crates" / path).read_text().splitlines()
    source = "".join(" ".join(line.partition("//")[0] for line in lines).split())
    for cut in cuts:
        if source.count("".join(cut.split())) != 1:
            raise SystemExit(f"review {path}: {cut}")
    print(f"Checked {len(cuts)} adapter cuts in {path}")


def main():
    post = ("postcondition not satisfied",)
    core = "ritsu-core-proto/"
    tls = "ritsu-tls/"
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
    refuse("crates", core + "src/mark_steps.rs", core + "proofs/scheduler_marks.rs", [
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
    refuse("crates", core + "src/park_token.rs", core + "proofs/foreign_park.rs", [
        ("forget an unpark before park", "*woken = true;", "*woken = false;"),
        ("skip the first ring", "    !was\n", "    was\n"),
        ("reuse a consumed wake", "*woken = false;", "*woken = true;"),
    ], "--verify-only-module", "park_token", also=("verus-async/proofs/shared/work.rs",), expected=post)
    refuse("crates", core + "src/room/stock_word.rs", core + "proofs/stock_credit.rs", [
        ("drop the low field credit", "word.compare_exchange(seen, next, AcqRel, Acquire)",
         "word.compare_exchange(seen, seen, AcqRel, Acquire)"),
        ("drop the return stamp", "Some(_) => prior_stamp + 1", "Some(_) => prior_stamp"),
        ("ignore the return spill threshold", "Some(limit) if low >= limit => return false,", ""),
        ("allow a credit into a stopped part", "if seen & STOPPED != 0 || credit", "if credit"),
        ("reuse a stale capacity observation", "word.compare_exchange(seen, next, AcqRel, Acquire)",
         "word.compare_exchange(next, next, AcqRel, Acquire)"),
    ], "--verify-only-module", "stock_word", also=("verus-async/proofs/shared/work.rs",), expected=post)


if __name__ == "__main__":
    main()
