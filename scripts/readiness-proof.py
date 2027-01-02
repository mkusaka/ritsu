"""Change src/readiness.rs of the prototype to wrong rules. The proof has to refuse each one."""
from pathlib import Path
import re
import runpy

ROOT = Path(__file__).resolve().parents[1]
CRATE = ROOT / "crates/ritsu-core-proto"
refuse = runpy.run_path(str(ROOT / "scripts/wrong_rules.py"))["refuse"]

SETTLE = "        self.settle(side, &mut table);\n"
WRONG = [
    ("a waiter does not look whether the side is ready", """    if is_ready(word) {
        None
    } else {
        Some(word | WAITING)
    }
""", "    Some(word | WAITING)\n"),
    ("a waiter does not say so in the word", "        Some(word | WAITING)\n", "        Some(word)\n"),
    ("a refused waiter is stored", """        if !self.announce(side, &mut table) {
            self.unlock(table);
            return None;
        }
""", "        let _refused = self.announce(side, &mut table);\n"),
    ("the only waiter says so and is not stored", "let old = table.put_alone(side, waiter);", "let old = Some(waiter);"),
    ("one of several says so and is not stored", "let (number, old) = table.put(side, number, waiter);", "let (number, old) = (number.unwrap(), Some(waiter));"),
    ("a waiter is stored on the other side", "table.put_alone(side, waiter)", "table.put_alone(if let Side::Read = side { Side::Write } else { Side::Read }, waiter)"),
    ("trust a transfer at the kernel cap", "count < asked && count < 1 << 30", "count < asked && count <= 1 << 30"),
    ("ignore refusal", "if signs.broken { BROKEN }", "if false { BROKEN }"),
    ("ignore a close report", "if signs.closed { CLOSED }", "if false { CLOSED }"),
    ("trust a short read at urgent data", "self.0 & (CLOSED | URGENT) == 0", "self.0 & CLOSED == 0"),
    ("test the wrong refusal bit", "self.0 & BROKEN != 0", "self.0 & CLOSED != 0"),
    ("an edge does not make the side ready", "word.wrapping_add(EDGE) | READY | closed", "word.wrapping_add(EDGE) | closed"),
    ("an edge is not counted", "    word.wrapping_add(EDGE) | READY | closed", "    word | READY | closed"),
    ("an edge clears the sign of the waiters", "    word.wrapping_add(EDGE) | READY | closed", "    word.wrapping_add(EDGE) & !WAITING | READY | closed"),
    ("discard a detached batch after unlock", "self.unlock(table);\n        woken\n", "self.unlock(table);\n        Woken::Nobody\n"),
    ("deliver the wrong direction", "let batch = self.edge(Side::Read, signs);", "let batch = self.edge(Side::Write, signs);"),
    ("omit the second half of a close", "        if writable {\n", "        if writable && !readable {\n"),
    ("an edge leaves the waiters", "        let woken = table.take_all(side);\n", "        let woken = Woken::Nobody;\n"),
    ("an edge that saw waiters does not take the lock", "if !before.is_ok_and(has_waiters) {", "if true {"),
    ("an edge takes the waiters of the other side", "table.take_all(side)", "table.take_all(if let Side::Read = side { Side::Write } else { Side::Read })"),
    ("the sign stays after an edge took the waiters", "        let woken = table.take_all(side);\n" + SETTLE, "        let woken = table.take_all(side);\n"),
    ("the sign stays after the last waiter left", SETTLE + """        self.unlock(table);
        // Code of a user.
""", """        self.unlock(table);
        // Code of a user.
"""),
    ("the sign goes while others wait", "        if table.is_empty(side) {\n", "        if true {\n"),
    ("the sign of the other side goes", "let _changed = self.change(side, Step::NoWaiter);", "let _changed = self.change(Side::Read, Step::NoWaiter);"),
    ("nothing left clears a newer edge", """    if word / EDGE == seen.0 / EDGE {
        Some(word & !READY)
    } else {
        None
    }
""", "    Some(word & !READY)\n"),
    ("the CAS uses the current generation instead of the attempt's", "after_nothing_left(word, seen),", "after_nothing_left(word, Seen(word)),"),
    ("nothing left clears the sign of the waiters", "        Some(word & !READY)\n", "        Some(word & !(READY | WAITING))\n"),
    ("without waiters the side is not ready either", "    word & !WAITING\n", "    word & !(WAITING | READY)\n"),
]


STORAGE = [
    ("issue the reserved short number", "slot.is_none() && !slot.has_seat() && next.get() < u32::MAX",
     "slot.is_none() && !slot.has_seat()"),
    ("reuse a long ticket", "self.0.get().saturating_add(1)", "self.0.get()"),
    ("reuse a ticket for an unticketed waiter", "*last = next_short(*last);", "let _ = *last;"),
    ("promote with the other side's number", "Line::promote(last[1], waiting[1].take())", "Line::promote(last[0], waiting[1].take())"),
    ("discard a waiter on promotion", "Line::promote(last[0], waiting[0].take())", "Line::promote(last[0], None)"),
    ("replace the first promoted waiter instead of the matching one", "&mut line.waiting[i].1", "&mut line.waiting[0].1"),
    ("accept a different ticket in the search", "if other.0.get() == number.0.get()", "if other.0.get() != number.0.get()"),
    ("withdraw an unrelated inline registration", "if u64::from(last[side as usize].get()) == number.0.get()", "if true"),
    ("withdraw the wrong promoted registration", "line.waiting.remove(at)?", "line.waiting.remove(0)?"),
    ("drop the single waiter instead of forwarding it", "Self::One(waiter) => {\n                wake(waiter);", "Self::One(waiter) => {\n                drop(waiter);"),
    ("drop the promoted waiters instead of forwarding them", "                    wake(waiter);", "                    drop(waiter);"),
    ("reverse the delivery order", "waiters.pop_front().unwrap()", "waiters.pop_back().unwrap()"),
    ("the inline batch loses its waiter", "Some(waiter) => Woken::One(waiter)", "Some(_) => Woken::Nobody"),
    ("the promoted batch drains the wrong side", "let waiting = &mut lines[side as usize].waiting;",
     "let waiting = &mut lines[1 - side as usize].waiting;"),
    ("the retained row loses its waiter", "Some((_, waiter)) => Woken::One(waiter)", "Some(_) => Woken::Nobody"),
    ("the promoted batch returns empty", "Woken::All(all)", "Woken::Nobody"),
    ("a promoted singleton looks empty", "waiting.len() == 0", "waiting.len() <= 1"),
]


KEYS = [
    ("issue a number twice", "(last + 1) % NUMBERS", "last % NUMBERS"),
    ("pack a smaller generation", "number << SLOT_BITS | u64::from(slot)", "(number & 0xffff) << SLOT_BITS | u64::from(slot)"),
    ("truncate the slot", "(key & ((1 << SLOT_BITS) - 1)) as u32", "(key & 0xffff) as u32"),
    ("accept a stale event", "number == key >> SLOT_BITS", "number <= key >> SLOT_BITS"),
]


def check_locks(text):
    """The proof says what holds at `unlock`. So a guard may not end in another way."""
    release = "crate::moving_core::sys::release(table);"
    if ("pub(crate) use std::mem::drop as release;" not in (CRATE.parent / "ritsu/src/core/sys.rs").read_text()
            or text.count(release) != 1 or release not in text.split("    fn unlock(")[1].split(" fn ")[0]):
        raise SystemExit("readiness.rs: unlock must release its guard through std::mem::drop")
    for body in text[text.index("    fn unlock("):].split(" fn ")[1:]:
        name = body[:body.index("(")].split("<")[0]
        _, *locked = re.split(r"self\.lock\(\)|self\.enter\(side\) else \{\s*return false;\s*\}", body)
        ends = sum(part.count("return") + 1 for part in locked)
        # Its caller gets the guard.
        ended = body.count("self.unlock(table)") + (name == "enter" and body.count("\n        Some(table)\n"))
        if ended != ends or "self.enter(" in body and not locked or "self.table" in body or name != "unlock" and "drop(table)" in body:
            raise SystemExit(f"readiness.rs: {name} does not end the lock with unlock")


def observed_empty(reject):
    reject("ritsu/src/core/readiness.rs", [
        ("forget the generation before the operation", "Some(Seen(word))", "Some(Seen(word & READY))"),
    ], "--verify-only-module", "readiness", "--verify-function", "snapshot")
    reject("ritsu/src/core/readiness.rs", [
        ("refresh the snapshot after observing empty", "self.change(side, Step::NothingLeft(seen))",
         "self.change(side, Step::NothingLeft(Seen(self.read(side))))"),
    ], "--verify-only-module", "readiness", "--verify-function", "*nothing_left")
    reject("ritsu/src/core/readiness.rs", [
        ("compare only 26 generation bits", "if word / EDGE == seen.0 / EDGE {",
         "if word / EDGE % (1 << 26) == seen.0 / EDGE % (1 << 26) {"),
    ], "--verify-only-module", "readiness", "--verify-function", "after_nothing_left")


def accepted_seat_cut():
    # The readiness proof abstracts the extra field; this link checks the native Arc owners.
    cuts = {
        "net.rs": ("let kept = match admit(peer)", "Io::own_held(socket, Held(release))?",
                   "(TcpStream(Async(io)), Keep(registration))"),
        "readiness.rs": ("fn with_table(table: Mutex<Table<W>>) -> Self", "self.0.run();"),
        "waiters.rs": ("waiting: [Inline::empty(), Inline(Slot::Empty(Some(held)))]",
                       "Slot::Empty(held) => Line { _held: held.take(), ..write },"),
        "source.rs": ("let table = crate::waiters::Table::holding(held);",
                      "Arc::new(Readiness::with_table(std::sync::Mutex::new(table)))",
                      "io.enter_with(readiness.clone(), |place| io.place.set(place).is_ok())?;",
                      "Ok((io, readiness))", "readiness: readiness.clone()",
                      "let registration = self.unregister(); drop(self.source.take()); drop(registration);"),
    }
    for name, expected in cuts.items():
        path = CRATE / "src" / name
        if name in ("readiness.rs", "waiters.rs"):
            path = CRATE.parent / "ritsu/src/core" / name
        source = "".join(path.read_text().split())
        for cut in expected:
            if source.count("".join(cut.split())) != 1:
                raise SystemExit(f"review accepted seat link in {name}: {cut}")


    for name, expected in {
        "core/source.rs": ("Arc::new(Readiness::with_table(Mutex::new(table)))",
                           "io.enter_with(&readiness, |place| io.place.set(place).is_ok())?;",
                           "let registration = self.unregister(); drop(self.source.take()); drop(registration);",
                           'self.place.get().expect("admitted source").readiness.clone()'),
        "io/driver.rs": ("return Io::own_held(source, held).map(Self);", "self.0.keep()"),
        "io.rs": ("let keep = Keep(stream.keep());", "admit(peer).map(|release| Some(Held(release)))"),
    }.items():
        source = "".join((CRATE.parent / "ritsu/src" / name).read_text().split())
        for cut in expected:
            if source.count("".join(cut.split())) != 1:
                raise SystemExit(f"review public accepted seat link in {name}: {cut}")


def main(only_empty=False):
    check_locks((CRATE.parent / "ritsu/src/core/readiness.rs").read_text())
    accepted_seat_cut()
    checks = {"ritsu/src/core/readiness.rs": WRONG, "ritsu/src/core/waiters.rs": STORAGE, "ritsu/src/core/source/key.rs": KEYS}
    support = {"ritsu-core-proto/proofs/support/requests.rs", "ritsu/src/core/task/requests.rs",
               "verus-memory/proofs/support/std_specs.rs"}

    def reject(path, controls, *options):
        also = support | (checks.keys() - {path})
        refuse("crates", path, "ritsu-core-proto/proofs/readiness.rs",
               controls, *options, also=also)

    observed_empty(reject)
    if only_empty:
        return
    refuse("crates/ritsu-core-proto", "../ritsu/src/core/source/attempt.rs", "proofs/source_attempt.rs", [
        ("skip the fresh attempt on a cached miss", "if look && self.looking() {", "if false {"),
        ("let an interruption stand for WouldBlock", "matches!(error.kind(), io::ErrorKind::WouldBlock)",
         "matches!(error.kind(), io::ErrorKind::Interrupted)"),
    ], also=["proofs/support/source_attempt.rs"])
    for path, controls in checks.items():
        reject(path, controls)
    refused = "proof! { *store = Ghost(None); }\n        let Some(mut table) = self.enter(side) else {"
    reject("ritsu/src/core/readiness.rs", [
        ("lose the ticket on refusal", refused, refused + " *ticket = None;"),
        ("append instead of replacing a live ticket", "table.put(side, number, waiter)", "table.put(side, None, waiter)"),
        ("return a ticket for the opposite row", "Some(Ticket { side, number })", "Some(Ticket { side: Side::Write, number })"),
    ], "--verify-only-module", "readiness", "--verify-function", "*wait")
    reject("ritsu/src/core/readiness.rs", [
        ("end a watch without taking writers", "let writers = self.edge(Side::Write, signs);",
         "let writers = self.edge(Side::Read, signs);"),
    ], "--verify-only-module", "readiness", "--verify-function", "*end_watch")
    reject("ritsu/src/core/source/key.rs", [
        ("skip the worker key after a later promotion", "!worker && promoted", "promoted"),
        ("withdraw a promoted first key twice", "!worker && promoted", "false"),
    ], "--verify-only-module", "key", "--verify-function", "first_removed")
    reject("ritsu/src/core/waiters.rs", [
        ("lose the inline wake on the way to scratch", "Self::One(value) => batch.push(value)", "Self::One(value) => drop(value)"),
        ("reverse promoted wakes on the way to scratch", "row.pop_front()", "row.pop_back()"),
    ], "--verify-only-module", "storage", "--verify-function", "*append")


if __name__ == "__main__":
    main()
