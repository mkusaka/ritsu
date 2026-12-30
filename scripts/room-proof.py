"""Break the production admission, cancellation and FIFO service steps."""
from wrong_rules import refuse

# Reintroduce the distinguishing turn of each rejected policy on one seat.
# Ticket 0 is a retry, 1 a grant for 0341. For 0347 the first grant has
# already gone: retry 1 gets a notification, then immediate takes can win.
SERVICE = "    *free += units;\n    serve(waiting, served, free)"
GRANT_FIRST = """    *free += units;
    if *free == 1 && waiting.contains_key(&0) {
        if let Some((_, w)) = waiting.remove(&1) {
            *free -= 1;
            served.insert(1);
            let mut wake = Vec::new();
            wake.push(w);
            return wake;
        }
    }
    serve(waiting, served, free)"""
OFFER = """    *free += units;
    if *free == 1 {
        if let Some((_, w)) = waiting.remove(&1) {
            let mut wake = Vec::new();
            wake.push(w);
            return wake;
        }
    }
    serve(waiting, served, free)"""

WRONG = [
    ("0341 grants always first: bypass retry 0", SERVICE, GRANT_FIRST),
    ("0347 alternate: offer retry 1 without reserving before expiry", SERVICE, OFFER),
    ("lose shutdown callbacks", "std::mem::swap(waiting, &mut all);", ""),
    ("keep a stale waker", "std::mem::swap(&mut entry.1, &mut wake);", ""),
    ("reuse a ticket", "*next += 1;", "*next += 0;"),
    ("claim twice", "served.remove(&id)", "served.contains(&id)"),
    ("credit the caller's unit to the stock too", "let credit = units as u64 - 1;", "let credit = units as u64;"),
    ("pass a waiting caller", "!closed && waiting.is_empty()", "!closed"),
    ("lose a cancelled reservation", "*free += units;\n    }", "*free += 0;\n    }"),
    ("skip an exact fit", "if units > *free {", "if units >= *free {"),
    ("serve for free", "*free -= units;\n        let (number", "*free -= 0;\n        let (number"),
    ("lose the grant", "served.insert(number);", ""),
    ("lose the wake", "wake.push(waker);", "let _ = waker;"),
]

if __name__ == "__main__":
    root = "ritsu-core-proto/proofs/room.rs"
    line = "ritsu-core-proto/src/room/line.rs"
    also = ("verus-memory/proofs/support/std_specs.rs", "ritsu-core-proto/proofs/support/handoff.rs")
    refuse("crates", line, root, WRONG, also=also)
    refuse("crates", root, root, [
        ("redeem another ticket's receipt", "instance.redeem(id,", "instance.redeem(0,"),
    ], also=(*also, line), expected=("precondition not satisfied",))
