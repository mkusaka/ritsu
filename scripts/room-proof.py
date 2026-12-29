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

if __name__ == "__main__":
    refuse("crates", "ritsu-core-proto/src/room/line.rs", "ritsu-core-proto/proofs/room.rs", WRONG,
           also=("verus-memory/proofs/support/std_specs.rs",))
