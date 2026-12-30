"""Break the production admission, cancellation and FIFO service steps."""
from wrong_rules import refuse

WRONG = [
    ("pass a waiting caller", "!closed && waiting.is_empty() &&", "!closed &&"),
    ("lose a cancelled reservation", "*free += units;", "*free += 0;"),
    ("skip an exact fit", "if units > *free {", "if units >= *free {"),
    ("serve for free", "*free -= units;\n        let (number", "*free -= 0;\n        let (number"),
    ("lose the grant", "served.insert(number);", ""),
    ("lose the wake", "wake.push(waker);", "let _ = waker;"),
]

RETRY = [
    ("grants always first", "if *retry_next {", "if false {"),
    ("retries always first", "if *retry_next {", "if true {"),
    ("requeue behind newcomers", "Some(id) => id,", "Some(id) => *next,"),
    ("lose cancellation handoff", "!closed && !passed && old.is_none()", "false"),
    ("wake on withdrawal before selection", "!passed && old.is_none()", "!passed"),
    ("pass twice after failed delivery", "let pass = !closed && !passed &&", "let pass = !closed &&"),
    ("reserve the returned seats", "*free += units;", "*free += 0;"),
    ("offer previously free seats again", "free.saturating_sub(before)", "free"),
    ("skip the last retry", "calls.len() < count", "calls.len() < count.saturating_sub(1)"),
    ("pass the ticket limit", "id <= failed || id > limit", "id <= failed"),
    ("stop short of the ticket limit", "id > limit", "id >= limit"),
    ("lose shutdown callbacks", "std::mem::swap(line, &mut all);", ""),
]

if __name__ == "__main__":
    line = "ritsu-core-proto/src/room/line.rs"
    retry = "ritsu-core-proto/src/room/retry_steps.rs"
    proof = "ritsu-core-proto/proofs/room.rs"
    shared = ("verus-memory/proofs/support/std_specs.rs", "ritsu-core-proto/proofs/support/retry_wait.rs")
    refuse("crates", line, proof, WRONG, also=(*shared, retry))
    refuse("crates", retry, proof, RETRY, also=(*shared, line))
